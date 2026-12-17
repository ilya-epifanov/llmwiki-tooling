use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::config::{LinkSide, MatchMode, RuleConfig, RulePredicate, Severity, WikiConfig};
use crate::error::WikiError;
use crate::frontmatter::Frontmatter;
use crate::link_index::LinkIndex;
use crate::markdown_links::reference_labels_match;
use crate::page::PageId;
use crate::wiki::Wiki;

/// Severity filter for lint output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeverityFilter {
    /// Show all non-off checks (default).
    All,
    /// Show only errors.
    ErrorOnly,
    /// Show only warnings.
    WarnOnly,
}

struct LintResult {
    errors: usize,
    warnings: usize,
}

impl LintResult {
    fn new() -> Self {
        Self {
            errors: 0,
            warnings: 0,
        }
    }

    fn tally(&mut self, count: usize, severity: Severity) {
        match severity {
            Severity::Error => self.errors += count,
            Severity::Warn => self.warnings += count,
            Severity::Off => {}
        }
    }

    fn merge(&mut self, other: Self) {
        self.errors += other.errors;
        self.warnings += other.warnings;
    }
}

fn should_show(severity: Severity, filter: SeverityFilter) -> bool {
    match (severity, filter) {
        (Severity::Off, _) => false,
        (_, SeverityFilter::All) => true,
        (Severity::Error, SeverityFilter::ErrorOnly) => true,
        (Severity::Warn, SeverityFilter::WarnOnly) => true,
        _ => false,
    }
}

/// Run all lint checks. Returns the number of errors (not warnings).
pub fn lint(wiki: &Wiki, filter: SeverityFilter) -> Result<usize, WikiError> {
    let mut result = LintResult::new();
    let config = wiki.config();

    // Wiki-wide structural checks
    let needs_broken_links = should_show(config.checks.broken_links, filter)
        || should_show(config.checks.unmanaged_broken_links, filter);
    let needs_orphan_pages = should_show(config.checks.orphan_pages, filter);
    let link_index = (needs_broken_links || needs_orphan_pages)
        .then(|| LinkIndex::build(wiki))
        .transpose()?;

    if let Some(index) = &link_index {
        if needs_broken_links {
            result.merge(run_broken_links(wiki, filter, index)?);
        }

        if needs_orphan_pages {
            let count = run_orphan_pages(wiki, index);
            result.tally(count, config.checks.orphan_pages);
        }
    }

    if should_show(config.checks.index_coverage, filter)
        && let Some(index_path) = wiki.index_path()
    {
        if index_path.is_file() {
            let count = run_index_coverage(wiki, &index_path)?;
            result.tally(count, config.checks.index_coverage);
        } else {
            eprintln!(
                "warn: index file '{}' not found, skipping index coverage",
                index_path.display()
            );
        }
    }

    result.merge(run_reference_definitions(wiki, filter)?);

    // Parameterized rules
    for rule in &config.rules {
        let severity = rule.severity();
        if !should_show(severity, filter) {
            continue;
        }
        let count = run_rule(wiki, rule)?;
        result.tally(count, severity);
    }

    if result.errors > 0 || result.warnings > 0 {
        let mut parts = Vec::new();
        if result.errors > 0 {
            parts.push(format!("{} error(s)", result.errors));
        }
        if result.warnings > 0 {
            parts.push(format!("{} warning(s)", result.warnings));
        }
        eprintln!("{}", parts.join(", "));
    }

    Ok(result.errors)
}

fn run_rule(wiki: &Wiki, rule: &RuleConfig) -> Result<usize, WikiError> {
    match rule {
        RuleConfig::RequiredSections {
            dirs,
            when,
            sections,
            severity,
            ..
        } => run_required_sections(wiki, dirs, when.as_ref(), sections, *severity),
        RuleConfig::RequiredFrontmatter {
            dirs,
            when,
            fields,
            severity,
            ..
        } => run_required_frontmatter(wiki, dirs, when.as_ref(), fields, *severity),
        RuleConfig::MirrorParity {
            left,
            right,
            severity,
            ..
        } => run_mirror_parity(wiki, left, right, *severity),
        RuleConfig::CitationPattern {
            name,
            dirs,
            when,
            pattern,
            match_in,
            match_mode,
            severity,
        } => run_citation_pattern(
            wiki,
            name,
            dirs,
            when.as_ref(),
            pattern,
            match_in,
            *match_mode,
            *severity,
        ),
        RuleConfig::ReciprocalLink {
            name,
            from,
            to,
            severity,
        } => run_reciprocal_link(wiki, name, from, to, *severity),
    }
}

/// Links written in one page's frontmatter field.
struct FieldLinks {
    /// Number of links written, resolved or not.
    written: usize,
    /// Pages the resolvable links point at.
    pages: Vec<PageId>,
}

/// Read the links in `field` of the page at `file_path`. A missing field holds
/// no links; `Err` explains why the field cannot hold links.
fn field_links(
    wiki: &Wiki,
    file_path: &Path,
    field: &str,
) -> Result<Result<FieldLinks, String>, WikiError> {
    let Ok(frontmatter) = wiki.file(file_path)?.frontmatter() else {
        return Ok(Err("frontmatter is not valid YAML".to_owned()));
    };
    let values = match frontmatter.and_then(|fm| fm.get(field)) {
        None => Vec::new(),
        Some(serde_yml::Value::String(text)) => vec![text.as_str()],
        Some(serde_yml::Value::Sequence(items)) => {
            let Some(texts) = items.iter().map(serde_yml::Value::as_str).collect() else {
                return Ok(Err(format!(
                    "'{field}' must be text or a list of text; quote links, as in \"[[Page]]\""
                )));
            };
            texts
        }
        Some(_) => {
            return Ok(Err(format!("'{field}' must be text or a list of text")));
        }
    };
    let links = values
        .into_iter()
        .flat_map(crate::markdown_document::parse_internal_links)
        .collect::<Vec<_>>();
    Ok(Ok(FieldLinks {
        written: links.len(),
        pages: links
            .iter()
            .filter_map(|link| wiki.resolve_internal_link(file_path, link))
            .map(|(page, _)| page.clone())
            .collect(),
    }))
}

/// A page's path and the links in its side's field.
type SideLinks<'a> = (&'a Path, Result<FieldLinks, String>);

/// The field's links, or `None` after recording why the field cannot hold
/// links. Records a finding when the link count differs from `side.count`.
fn valid_field<'a>(
    path: &Path,
    side: &LinkSide,
    field: &'a Result<FieldLinks, String>,
    findings: &mut Vec<String>,
) -> Option<&'a FieldLinks> {
    let field = match field {
        Ok(field) => field,
        Err(problem) => {
            findings.push(format!("{}: {problem}", path.display()));
            return None;
        }
    };
    if let Some(count) = side.count
        && field.written != count
    {
        findings.push(format!(
            "{}: '{}' has {} links (expected {count})",
            path.display(),
            side.field,
            field.written
        ));
    }
    Some(field)
}

/// Each `from` page's field links `to` pages (exactly `count` if set), and each
/// of those links back in its own field; each link from a `to` page's field
/// into `from` pages is matched by a link back.
fn run_reciprocal_link(
    wiki: &Wiki,
    name: &str,
    from: &LinkSide,
    to: &LinkSide,
    severity: Severity,
) -> Result<usize, WikiError> {
    let side_links = |side: &LinkSide| -> Result<HashMap<PageId, SideLinks>, WikiError> {
        let mut links = HashMap::new();
        for page in scoped_pages(wiki, &side.dirs, side.when.as_ref())? {
            let id = PageId::from_path(&page.file_path).expect("scoped pages are Markdown files");
            let field = field_links(wiki, &page.file_path, &side.field)?;
            links.insert(id, (page.rel_path, field));
        }
        Ok(links)
    };
    let from_links = side_links(from)?;
    let to_links = side_links(to)?;
    let links_back = |links: &HashMap<PageId, SideLinks>, page: &PageId, target: &PageId| matches!(links.get(page), Some((_, Ok(field))) if field.pages.contains(target));
    let display = |page: &PageId| wiki.display_name(page).unwrap_or(page.as_str()).to_owned();

    let mut findings = Vec::new();
    for (page, (path, field)) in &from_links {
        let Some(field) = valid_field(path, from, field, &mut findings) else {
            continue;
        };
        for target in &field.pages {
            match to_links.get(target) {
                None => findings.push(format!(
                    "{}: '{}' links {}, which is outside the rule's 'to' pages",
                    path.display(),
                    from.field,
                    display(target)
                )),
                Some((target_path, _)) if !links_back(&to_links, target, page) => {
                    findings.push(format!(
                        "{}: '{}' does not link {}, whose '{}' links it",
                        target_path.display(),
                        to.field,
                        display(page),
                        from.field
                    ));
                }
                Some(_) => {}
            }
        }
    }
    for (page, (path, field)) in &to_links {
        let Some(field) = valid_field(path, to, field, &mut findings) else {
            continue;
        };
        for source in &field.pages {
            if from_links.contains_key(source) && !links_back(&from_links, source, page) {
                findings.push(format!(
                    "{}: '{}' links {}, whose '{}' does not link back",
                    path.display(),
                    to.field,
                    display(source),
                    from.field
                ));
            }
        }
    }
    findings.sort();
    findings.dedup();
    for finding in &findings {
        eprintln!("{severity}[{name}]: {finding}");
    }
    Ok(findings.len())
}

fn run_broken_links(
    wiki: &Wiki,
    filter: SeverityFilter,
    link_index: &LinkIndex,
) -> Result<LintResult, WikiError> {
    let mut result = LintResult::new();
    for broken in link_index.broken_links() {
        let severity = if wiki.is_managed_file(&broken.source_path) {
            wiki.config().checks.broken_links
        } else {
            wiki.config().checks.unmanaged_broken_links
        };
        if !should_show(severity, filter) {
            continue;
        }

        let source = wiki.file(&broken.source_path)?.source();
        let rel_path = wiki.rel_path(&broken.source_path);
        let ref_text = &source[broken.link.byte_range.clone()];
        eprintln!(
            "{severity}[broken-link]: {} in {}",
            ref_text.trim(),
            rel_path.display(),
        );
        eprintln!("  -> {}", broken.reason);
        result.tally(1, severity);
    }
    Ok(result)
}

/// Report reference definitions whose label names one page but whose
/// destination is another (`conflicting_definitions`), and definitions no
/// reference uses (`unused_definitions`).
fn run_reference_definitions(wiki: &Wiki, filter: SeverityFilter) -> Result<LintResult, WikiError> {
    let conflicting = wiki.config().checks.conflicting_definitions;
    let unused = wiki.config().checks.unused_definitions;
    let mut result = LintResult::new();
    if !should_show(conflicting, filter) && !should_show(unused, filter) {
        return Ok(result);
    }
    for file_path in wiki.scannable_files() {
        let document = wiki.file(file_path)?;
        let rel_path = wiki.rel_path(file_path);
        for definition in document.reference_definitions() {
            let line = document.source()[definition.byte_range.clone()].trim();
            if should_show(conflicting, filter)
                && let Some((named, _)) = wiki.find(&definition.label)
                && let Some((target, _)) = wiki.resolve_path(
                    file_path,
                    definition.destination.split('#').next().unwrap_or_default(),
                )
                && named != target
            {
                eprintln!(
                    "{conflicting}[conflicting-definition]: {line} in {}",
                    rel_path.display()
                );
                eprintln!(
                    "  -> label names {}, but the destination is {}",
                    wiki.display_name(named).unwrap_or(named.as_str()),
                    wiki.display_name(target).unwrap_or(target.as_str()),
                );
                result.tally(1, conflicting);
            }
            if should_show(unused, filter)
                && !document
                    .reference_uses()
                    .iter()
                    .any(|label| reference_labels_match(label, &definition.label))
            {
                eprintln!(
                    "{unused}[unused-definition]: {line} in {}",
                    rel_path.display()
                );
                result.tally(1, unused);
            }
        }
    }
    Ok(result)
}

fn run_orphan_pages(wiki: &Wiki, link_index: &LinkIndex) -> usize {
    let orphans = link_index.orphans(wiki);
    for page_id in &orphans {
        if let Some(rel_path) = wiki.get(page_id) {
            eprintln!(
                "error[orphan]: {} has no inbound internal links",
                rel_path.display(),
            );
        }
    }
    orphans.len()
}

fn run_index_coverage(wiki: &Wiki, index_path: &std::path::Path) -> Result<usize, WikiError> {
    let referenced: std::collections::HashSet<PageId> = wiki
        .file(index_path)?
        .internal_links()
        .iter()
        .filter_map(|link| wiki.resolve_internal_link(index_path, link))
        .map(|(page, _)| page.clone())
        .collect();

    let mut count = 0;
    for (page_id, rel_path) in wiki.pages() {
        if !referenced.contains(page_id) {
            eprintln!(
                "error[not-in-index]: {} is not listed in index",
                rel_path.display(),
            );
            count += 1;
        }
    }
    Ok(count)
}

struct ScopedPage<'a> {
    rel_path: &'a Path,
    file_path: PathBuf,
}

fn scoped_pages<'a>(
    wiki: &'a Wiki,
    dirs: &[String],
    when: Option<&RulePredicate>,
) -> Result<Vec<ScopedPage<'a>>, WikiError> {
    let mut pages = Vec::new();
    for rel_path in wiki.pages().values() {
        if !dirs.is_empty() && !WikiConfig::matches_dirs(rel_path, dirs) {
            continue;
        }
        let file_path = wiki.abs_path(rel_path);
        if let Some(predicate) = when
            && !matches!(wiki.file(&file_path)?.frontmatter(), Ok(Some(fm)) if predicate_matches(predicate, fm))
        {
            continue;
        }
        pages.push(ScopedPage {
            rel_path,
            file_path,
        });
    }
    Ok(pages)
}

fn predicate_matches(predicate: &RulePredicate, fm: &Frontmatter) -> bool {
    fm.get_str_list(&predicate.field)
        .iter()
        .any(|value| *value == predicate.value)
}

fn run_required_sections(
    wiki: &Wiki,
    dirs: &[String],
    when: Option<&RulePredicate>,
    sections: &[String],
    severity: Severity,
) -> Result<usize, WikiError> {
    let mut count = 0;
    for page in scoped_pages(wiki, dirs, when)? {
        let headings = wiki.file(&page.file_path)?.headings();
        for required in sections {
            if !headings
                .iter()
                .any(|h| h.text.eq_ignore_ascii_case(required))
            {
                eprintln!(
                    "{severity}[missing-section]: {} is missing '## {required}'",
                    page.rel_path.display(),
                );
                count += 1;
            }
        }
    }
    Ok(count)
}

fn run_required_frontmatter(
    wiki: &Wiki,
    dirs: &[String],
    when: Option<&RulePredicate>,
    fields: &[String],
    severity: Severity,
) -> Result<usize, WikiError> {
    let mut count = 0;
    for page in scoped_pages(wiki, dirs, when)? {
        match wiki.file(&page.file_path)?.frontmatter() {
            Ok(Some(fm)) => {
                for field in fields {
                    if !fm.has_field(field) {
                        eprintln!(
                            "{severity}[missing-frontmatter]: {} is missing '{field}'",
                            page.rel_path.display(),
                        );
                        count += 1;
                    }
                }
            }
            Ok(None) => {
                eprintln!(
                    "{severity}[no-frontmatter]: {} has no frontmatter",
                    page.rel_path.display(),
                );
                count += 1;
            }
            Err(e) => {
                eprintln!(
                    "{severity}[bad-frontmatter]: {}: {e}",
                    page.rel_path.display(),
                );
                count += 1;
            }
        }
    }
    Ok(count)
}

fn run_mirror_parity(
    wiki: &Wiki,
    left: &str,
    right: &str,
    severity: Severity,
) -> Result<usize, WikiError> {
    let mut count = 0;

    let left_dir = wiki.root().path().join(left);
    let right_dir = wiki.root().path().join(right);

    let left_stems = collect_md_stems(wiki, &left_dir)?;
    let right_stems = collect_md_stems(wiki, &right_dir)?;

    for stem in &left_stems {
        if !right_stems.contains(stem) {
            eprintln!("{severity}[missing-mirror]: {left}/{stem}.md has no {right}/{stem}.md",);
            count += 1;
        }
    }
    for stem in &right_stems {
        if !left_stems.contains(stem) {
            eprintln!("{severity}[missing-mirror]: {right}/{stem}.md has no {left}/{stem}.md",);
            count += 1;
        }
    }

    Ok(count)
}

fn collect_md_stems(
    wiki: &Wiki,
    dir: &Path,
) -> Result<std::collections::HashSet<String>, WikiError> {
    let mut stems = std::collections::HashSet::new();
    if !dir.is_dir() {
        return Ok(stems);
    }
    for path in wiki
        .scannable_files()
        .iter()
        .filter(|path| path.starts_with(dir))
    {
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            stems.insert(stem.to_owned());
        }
    }
    Ok(stems)
}

/// Pre-loaded match directory data to avoid re-walking per citation capture.
enum MatchDirCache {
    Contents(Vec<String>),
    /// Stems stored lowercase for O(1) case-insensitive lookup.
    Stems(std::collections::HashSet<String>),
}

impl MatchDirCache {
    fn load(wiki: &Wiki, dir: &Path, mode: MatchMode) -> Result<Self, WikiError> {
        if !dir.is_dir() {
            return Ok(match mode {
                MatchMode::Content => Self::Contents(Vec::new()),
                MatchMode::Filename => Self::Stems(std::collections::HashSet::new()),
            });
        }
        let mut contents = Vec::new();
        let mut stems = std::collections::HashSet::new();
        for path in wiki
            .scannable_files()
            .iter()
            .filter(|path| path.starts_with(dir))
        {
            match mode {
                MatchMode::Content => contents.push(wiki.file(path)?.source().to_owned()),
                MatchMode::Filename => {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        stems.insert(stem.to_lowercase());
                    }
                }
            }
        }
        Ok(match mode {
            MatchMode::Content => Self::Contents(contents),
            MatchMode::Filename => Self::Stems(stems),
        })
    }

    fn contains(&self, needle: &str) -> bool {
        match self {
            Self::Contents(pages) => pages.iter().any(|c| c.contains(needle)),
            Self::Stems(stems) => stems.contains(&needle.to_lowercase()),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_citation_pattern(
    wiki: &Wiki,
    name: &str,
    dirs: &[String],
    when: Option<&RulePredicate>,
    pattern: &str,
    match_in: &str,
    match_mode: MatchMode,
    severity: Severity,
) -> Result<usize, WikiError> {
    let regex = regex_lite::Regex::new(pattern).expect("regex pre-validated at config load");

    let match_dir = wiki.root().path().join(match_in);
    let cache = MatchDirCache::load(wiki, &match_dir, match_mode)?;

    let mut count = 0;

    for page in scoped_pages(wiki, dirs, when)? {
        let source = wiki.file(&page.file_path)?.source();

        for cap in regex.captures_iter(source) {
            let Some(id) = cap.name("id").map(|m| m.as_str()) else {
                continue;
            };

            if !cache.contains(id) {
                eprintln!(
                    "{severity}[{name}]: {} references '{id}' but no matching page in {match_in}",
                    page.rel_path.display(),
                );
                count += 1;
            }
        }
    }

    Ok(count)
}
