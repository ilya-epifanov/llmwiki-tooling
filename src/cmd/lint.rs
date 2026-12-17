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

/// One problem a lint check reports. Its severity is the check's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Finding {
    tag: String,
    message: String,
    /// Explanation printed on its own line.
    detail: Option<String>,
}

impl Finding {
    fn new(tag: impl Into<String>, message: String) -> Self {
        Self {
            tag: tag.into(),
            message,
            detail: None,
        }
    }

    fn with_detail(self, detail: String) -> Self {
        Self {
            detail: Some(detail),
            ..self
        }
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
    Ok(report(&run_checks(wiki, filter)?))
}

/// The findings of every check `filter` shows, in check order, each with the
/// check's severity.
fn run_checks(
    wiki: &Wiki,
    filter: SeverityFilter,
) -> Result<Vec<(Severity, Vec<Finding>)>, WikiError> {
    let checks = &wiki.config().checks;
    let shown = |severity| should_show(severity, filter);
    let mut results = Vec::new();

    let needs_link_index = shown(checks.broken_links)
        || shown(checks.unmanaged_broken_links)
        || shown(checks.orphan_pages);
    if let Some(index) = needs_link_index
        .then(|| LinkIndex::build(wiki))
        .transpose()?
    {
        if shown(checks.broken_links) {
            results.push((checks.broken_links, broken_links(wiki, &index, true)?));
        }
        if shown(checks.unmanaged_broken_links) {
            results.push((
                checks.unmanaged_broken_links,
                broken_links(wiki, &index, false)?,
            ));
        }
        if shown(checks.orphan_pages) {
            results.push((checks.orphan_pages, orphan_pages(wiki, &index)));
        }
    }

    if shown(checks.index_coverage)
        && let Some(index_path) = wiki.index_path()
    {
        if index_path.is_file() {
            results.push((checks.index_coverage, index_coverage(wiki, &index_path)?));
        } else {
            eprintln!(
                "warn: index file '{}' not found, skipping index coverage",
                index_path.display()
            );
        }
    }

    if shown(checks.conflicting_definitions) {
        results.push((
            checks.conflicting_definitions,
            conflicting_definitions(wiki)?,
        ));
    }
    if shown(checks.unused_definitions) {
        results.push((checks.unused_definitions, unused_definitions(wiki)?));
    }

    for rule in &wiki.config().rules {
        if shown(rule.severity()) {
            results.push((rule.severity(), run_rule(wiki, rule)?));
        }
    }
    Ok(results)
}

/// Print each finding and a summary. Returns the number of errors.
fn report(results: &[(Severity, Vec<Finding>)]) -> usize {
    let mut errors = 0;
    let mut warnings = 0;
    for (severity, findings) in results {
        for finding in findings {
            eprintln!("{severity}[{}]: {}", finding.tag, finding.message);
            if let Some(detail) = &finding.detail {
                eprintln!("  -> {detail}");
            }
        }
        match severity {
            Severity::Error => errors += findings.len(),
            Severity::Warn => warnings += findings.len(),
            Severity::Off => {}
        }
    }
    if errors > 0 || warnings > 0 {
        let mut parts = Vec::new();
        if errors > 0 {
            parts.push(format!("{errors} error(s)"));
        }
        if warnings > 0 {
            parts.push(format!("{warnings} warning(s)"));
        }
        eprintln!("{}", parts.join(", "));
    }
    errors
}

fn run_rule(wiki: &Wiki, rule: &RuleConfig) -> Result<Vec<Finding>, WikiError> {
    match rule {
        RuleConfig::RequiredSections {
            dirs,
            when,
            sections,
            ..
        } => run_required_sections(wiki, dirs, when.as_ref(), sections),
        RuleConfig::RequiredFrontmatter {
            dirs, when, fields, ..
        } => run_required_frontmatter(wiki, dirs, when.as_ref(), fields),
        RuleConfig::MirrorParity { left, right, .. } => run_mirror_parity(wiki, left, right),
        RuleConfig::CitationPattern {
            name,
            dirs,
            when,
            pattern,
            match_in,
            match_mode,
            ..
        } => run_citation_pattern(
            wiki,
            name,
            dirs,
            when.as_ref(),
            pattern,
            match_in,
            *match_mode,
        ),
        RuleConfig::ReciprocalLink { name, from, to, .. } => {
            run_reciprocal_link(wiki, name, from, to)
        }
    }
}

/// A page on one side of a `reciprocal-link` rule.
struct SidePage<'a> {
    rel_path: &'a Path,
    /// Pages the resolvable links in the side's field point at; `None` when
    /// the field cannot hold links.
    links: Option<Vec<PageId>>,
}

impl SidePage<'_> {
    fn links_to(&self, target: &PageId) -> bool {
        self.links
            .as_ref()
            .is_some_and(|links| links.contains(target))
    }
}

/// Why `field` of `frontmatter` cannot hold links, if it cannot. A missing
/// field holds no links.
fn field_shape_problem(frontmatter: Option<&Frontmatter>, field: &str) -> Option<String> {
    match frontmatter.and_then(|fm| fm.get(field)) {
        None | Some(serde_yml::Value::String(_)) => None,
        Some(serde_yml::Value::Sequence(items)) => {
            items.iter().any(|item| item.as_str().is_none()).then(|| {
                format!("'{field}' must be text or a list of text; quote links, as in \"[[Page]]\"")
            })
        }
        Some(_) => Some(format!("'{field}' must be text or a list of text")),
    }
}

/// The pages of one rule side with their field links. Records a finding for
/// each field that cannot hold links or whose link count differs from
/// `side.count`.
fn side_pages<'a>(
    wiki: &'a Wiki,
    side: &LinkSide,
    findings: &mut Vec<String>,
) -> Result<HashMap<&'a PageId, SidePage<'a>>, WikiError> {
    let mut pages = HashMap::new();
    for page in scoped_pages(wiki, &side.dirs, side.when.as_ref())? {
        let document = wiki.file(&page.file_path)?;
        let problem = match document.frontmatter() {
            Ok(frontmatter) => field_shape_problem(frontmatter, &side.field),
            Err(_) => Some("frontmatter is not valid YAML".to_owned()),
        };
        let links = match problem {
            Some(problem) => {
                findings.push(format!("{}: {problem}", page.rel_path.display()));
                None
            }
            None => {
                let links = document.field_links(&side.field).collect::<Vec<_>>();
                if let Some(count) = side.count
                    && links.len() != count
                {
                    findings.push(format!(
                        "{}: '{}' has {} links (expected {count})",
                        page.rel_path.display(),
                        side.field,
                        links.len()
                    ));
                }
                Some(
                    links
                        .into_iter()
                        .filter_map(|link| wiki.resolve_internal_link(&page.file_path, link))
                        .map(|(page, _)| page.clone())
                        .collect(),
                )
            }
        };
        pages.insert(
            page.id,
            SidePage {
                rel_path: page.rel_path,
                links,
            },
        );
    }
    Ok(pages)
}

/// Each `from` page's field links `to` pages (exactly `count` if set), and each
/// of those links back in its own field; each link from a `to` page's field
/// into `from` pages is matched by a link back.
fn run_reciprocal_link(
    wiki: &Wiki,
    name: &str,
    from: &LinkSide,
    to: &LinkSide,
) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    let from_pages = side_pages(wiki, from, &mut findings)?;
    let to_pages = side_pages(wiki, to, &mut findings)?;
    let display = |page: &PageId| wiki.display_name(page).unwrap_or(page.as_str()).to_owned();

    for (&page, side_page) in &from_pages {
        for target in side_page.links.iter().flatten() {
            match to_pages.get(target) {
                None => findings.push(format!(
                    "{}: '{}' links {}, which is outside the rule's 'to' pages",
                    side_page.rel_path.display(),
                    from.field,
                    display(target)
                )),
                Some(target_page) if !target_page.links_to(page) => {
                    findings.push(format!(
                        "{}: '{}' does not link {}, whose '{}' links it",
                        target_page.rel_path.display(),
                        to.field,
                        display(page),
                        from.field
                    ));
                }
                Some(_) => {}
            }
        }
    }
    for (&page, side_page) in &to_pages {
        for source in side_page.links.iter().flatten() {
            if from_pages
                .get(source)
                .is_some_and(|source_page| !source_page.links_to(page))
            {
                findings.push(format!(
                    "{}: '{}' links {}, whose '{}' does not link back",
                    side_page.rel_path.display(),
                    to.field,
                    display(source),
                    from.field
                ));
            }
        }
    }
    findings.sort();
    findings.dedup();
    Ok(findings
        .into_iter()
        .map(|finding| Finding::new(name, finding))
        .collect())
}

/// Broken links in managed files, or in unmanaged files.
fn broken_links(
    wiki: &Wiki,
    link_index: &LinkIndex,
    managed: bool,
) -> Result<Vec<Finding>, WikiError> {
    let tag = if managed {
        "broken-link"
    } else {
        "unmanaged-broken-link"
    };
    let mut findings = Vec::new();
    for broken in link_index.broken_links() {
        if wiki.is_managed_file(&broken.source_path) != managed {
            continue;
        }
        let ref_text = wiki.file(&broken.source_path)?.text(&broken.link.span);
        findings.push(
            Finding::new(
                tag,
                format!(
                    "{} in {}",
                    ref_text.trim(),
                    wiki.rel_path(&broken.source_path).display()
                ),
            )
            .with_detail(broken.reason.to_string()),
        );
    }
    Ok(findings)
}

/// Reference definitions whose label names one page but whose destination is
/// another.
fn conflicting_definitions(wiki: &Wiki) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    for file_path in wiki.scannable_files() {
        let document = wiki.file(file_path)?;
        for definition in document.reference_definitions() {
            if let Some((named, _)) = wiki.find(&definition.label)
                && let Some((target, _)) = wiki.resolve_path(
                    file_path,
                    definition.destination.split('#').next().unwrap_or_default(),
                )
                && named != target
            {
                findings.push(
                    Finding::new(
                        "conflicting-definition",
                        format!(
                            "{} in {}",
                            document.source()[definition.byte_range.clone()].trim(),
                            wiki.rel_path(file_path).display()
                        ),
                    )
                    .with_detail(format!(
                        "label names {}, but the destination is {}",
                        wiki.display_name(named).unwrap_or(named.as_str()),
                        wiki.display_name(target).unwrap_or(target.as_str()),
                    )),
                );
            }
        }
    }
    Ok(findings)
}

/// Reference definitions no link or image uses.
fn unused_definitions(wiki: &Wiki) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    for file_path in wiki.scannable_files() {
        let document = wiki.file(file_path)?;
        for definition in document.reference_definitions() {
            if !document
                .reference_uses()
                .iter()
                .any(|label| reference_labels_match(label, &definition.label))
            {
                findings.push(Finding::new(
                    "unused-definition",
                    format!(
                        "{} in {}",
                        document.source()[definition.byte_range.clone()].trim(),
                        wiki.rel_path(file_path).display()
                    ),
                ));
            }
        }
    }
    Ok(findings)
}

fn orphan_pages(wiki: &Wiki, link_index: &LinkIndex) -> Vec<Finding> {
    link_index
        .orphans(wiki)
        .iter()
        .filter_map(|page_id| wiki.get(page_id))
        .map(|rel_path| {
            Finding::new(
                "orphan",
                format!("{} has no inbound internal links", rel_path.display()),
            )
        })
        .collect()
}

fn index_coverage(wiki: &Wiki, index_path: &Path) -> Result<Vec<Finding>, WikiError> {
    let referenced: std::collections::HashSet<PageId> = wiki
        .file(index_path)?
        .internal_links()
        .iter()
        .filter_map(|link| wiki.resolve_internal_link(index_path, link))
        .map(|(page, _)| page.clone())
        .collect();
    Ok(wiki
        .pages()
        .iter()
        .filter(|(page_id, _)| !referenced.contains(*page_id))
        .map(|(_, rel_path)| {
            Finding::new(
                "not-in-index",
                format!("{} is not listed in index", rel_path.display()),
            )
        })
        .collect())
}

struct ScopedPage<'a> {
    id: &'a PageId,
    rel_path: &'a Path,
    file_path: PathBuf,
}

fn scoped_pages<'a>(
    wiki: &'a Wiki,
    dirs: &[String],
    when: Option<&RulePredicate>,
) -> Result<Vec<ScopedPage<'a>>, WikiError> {
    let mut pages = Vec::new();
    for (id, rel_path) in wiki.pages() {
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
            id,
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
) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    for page in scoped_pages(wiki, dirs, when)? {
        let headings = wiki.file(&page.file_path)?.headings();
        for required in sections {
            if !headings
                .iter()
                .any(|h| h.text.eq_ignore_ascii_case(required))
            {
                findings.push(Finding::new(
                    "missing-section",
                    format!("{} is missing '## {required}'", page.rel_path.display()),
                ));
            }
        }
    }
    Ok(findings)
}

fn run_required_frontmatter(
    wiki: &Wiki,
    dirs: &[String],
    when: Option<&RulePredicate>,
    fields: &[String],
) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    for page in scoped_pages(wiki, dirs, when)? {
        match wiki.file(&page.file_path)?.frontmatter() {
            Ok(Some(fm)) => {
                for field in fields {
                    if !fm.has_field(field) {
                        findings.push(Finding::new(
                            "missing-frontmatter",
                            format!("{} is missing '{field}'", page.rel_path.display()),
                        ));
                    }
                }
            }
            Ok(None) => {
                findings.push(Finding::new(
                    "no-frontmatter",
                    format!("{} has no frontmatter", page.rel_path.display()),
                ));
            }
            Err(e) => {
                findings.push(Finding::new(
                    "bad-frontmatter",
                    format!("{}: {e}", page.rel_path.display()),
                ));
            }
        }
    }
    Ok(findings)
}

fn run_mirror_parity(wiki: &Wiki, left: &str, right: &str) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();

    let left_dir = wiki.root().path().join(left);
    let right_dir = wiki.root().path().join(right);

    let left_stems = collect_md_stems(wiki, &left_dir)?;
    let right_stems = collect_md_stems(wiki, &right_dir)?;

    for stem in &left_stems {
        if !right_stems.contains(stem) {
            findings.push(Finding::new(
                "missing-mirror",
                format!("{left}/{stem}.md has no {right}/{stem}.md"),
            ));
        }
    }
    for stem in &right_stems {
        if !left_stems.contains(stem) {
            findings.push(Finding::new(
                "missing-mirror",
                format!("{right}/{stem}.md has no {left}/{stem}.md"),
            ));
        }
    }

    Ok(findings)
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

fn run_citation_pattern(
    wiki: &Wiki,
    name: &str,
    dirs: &[String],
    when: Option<&RulePredicate>,
    pattern: &str,
    match_in: &str,
    match_mode: MatchMode,
) -> Result<Vec<Finding>, WikiError> {
    let regex = regex_lite::Regex::new(pattern).expect("regex pre-validated at config load");

    let match_dir = wiki.root().path().join(match_in);
    let cache = MatchDirCache::load(wiki, &match_dir, match_mode)?;

    let mut findings = Vec::new();
    for page in scoped_pages(wiki, dirs, when)? {
        let source = wiki.file(&page.file_path)?.source();

        for cap in regex.captures_iter(source) {
            let Some(id) = cap.name("id").map(|m| m.as_str()) else {
                continue;
            };

            if !cache.contains(id) {
                findings.push(Finding::new(
                    name,
                    format!(
                        "{} references '{id}' but no matching page in {match_in}",
                        page.rel_path.display()
                    ),
                ));
            }
        }
    }

    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiki::WikiRoot;

    /// Findings of the checks a wiki with `files` runs, as `tag: message`.
    fn findings(files: &[(&str, &str)]) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let root = WikiRoot::from_path(dir.path().to_path_buf()).unwrap();
        let config = WikiConfig::load(root.path()).unwrap().unwrap();
        let wiki = Wiki::build(root, config).unwrap();
        let mut findings = run_checks(&wiki, SeverityFilter::All)
            .unwrap()
            .into_iter()
            .flat_map(|(_, findings)| findings)
            .map(|finding| format!("{}: {}", finding.tag, finding.message))
            .collect::<Vec<_>>();
        findings.sort();
        findings
    }

    const BASE: &str =
        "index = \"\"\n\n[checks]\norphan_pages = \"off\"\n\n[[directories]]\npath = \"topics\"\n";

    #[test]
    fn required_sections_reports_missing_headings() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"required-sections\"\ndirs = [\"topics\"]\nsections = [\"See also\", \"Summary\"]\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                ("topics/A.md", "# A\n\n## see also\n"),
            ]),
            ["missing-section: topics/A.md is missing '## Summary'"]
        );
    }

    #[test]
    fn mirror_parity_reports_unpaired_files_on_both_sides() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"mirror-parity\"\nleft = \"topics\"\nright = \"raw\"\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                ("topics/A.md", "# A\n"),
                ("topics/B.md", "# B\n"),
                ("raw/B.md", "b\n"),
                ("raw/C.md", "c\n"),
            ]),
            [
                "missing-mirror: raw/C.md has no topics/C.md",
                "missing-mirror: topics/A.md has no raw/A.md",
            ]
        );
    }

    #[test]
    fn citation_pattern_reports_ids_missing_from_match_dir() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"citation-pattern\"\nname = \"arxiv\"\ndirs = [\"topics\"]\npattern = 'arxiv\\.org/abs/(?P<id>\\d{{4}}\\.\\d{{4,5}})'\nmatch_in = \"papers\"\nmatch_mode = \"content\"\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                (
                    "topics/A.md",
                    "# A\n\narxiv.org/abs/2401.00001 and arxiv.org/abs/2401.00002\n",
                ),
                ("papers/P.md", "Source: arxiv.org/abs/2401.00001\n"),
            ]),
            ["arxiv: topics/A.md references '2401.00002' but no matching page in papers"]
        );
    }
}
