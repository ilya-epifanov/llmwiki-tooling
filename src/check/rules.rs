//! Rule checks: `[[rules]]` entries scoped to directories and frontmatter.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::check::Finding;
use crate::config::{LinkSide, MatchMode, RuleConfig, RulePredicate, WikiConfig};
use crate::error::WikiError;
use crate::frontmatter::Frontmatter;
use crate::page::PageId;
use crate::wiki::Wiki;

pub(crate) fn run_rule(wiki: &Wiki, rule: &RuleConfig) -> Result<Vec<Finding>, WikiError> {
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
    findings: &mut Vec<(&'a Path, String)>,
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
                findings.push((page.rel_path, problem));
                None
            }
            None => {
                let links = document.field_links(&side.field).collect::<Vec<_>>();
                if let Some(count) = side.count
                    && links.len() != count
                {
                    findings.push((
                        page.rel_path,
                        format!(
                            "'{}' has {} links (expected {count})",
                            side.field,
                            links.len()
                        ),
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
                None => findings.push((
                    side_page.rel_path,
                    format!(
                        "'{}' links {}, which is outside the rule's 'to' pages",
                        from.field,
                        display(target)
                    ),
                )),
                Some(target_page) if !target_page.links_to(page) => {
                    findings.push((
                        target_page.rel_path,
                        format!(
                            "'{}' does not link {}, whose '{}' links it",
                            to.field,
                            display(page),
                            from.field
                        ),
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
                findings.push((
                    side_page.rel_path,
                    format!(
                        "'{}' links {}, whose '{}' does not link back",
                        to.field,
                        display(source),
                        from.field
                    ),
                ));
            }
        }
    }
    findings.sort();
    findings.dedup();
    Ok(findings
        .into_iter()
        .map(|(path, message)| Finding::new(path, name, message))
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
                    page.rel_path,
                    "missing-section",
                    format!("is missing '## {required}'"),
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
                            page.rel_path,
                            "missing-frontmatter",
                            format!("is missing '{field}'"),
                        ));
                    }
                }
            }
            Ok(None) => {
                findings.push(Finding::new(
                    page.rel_path,
                    "no-frontmatter",
                    "has no frontmatter".to_owned(),
                ));
            }
            Err(e) => {
                findings.push(Finding::new(
                    page.rel_path,
                    "bad-frontmatter",
                    e.to_string(),
                ));
            }
        }
    }
    Ok(findings)
}

fn run_mirror_parity(wiki: &Wiki, left: &str, right: &str) -> Result<Vec<Finding>, WikiError> {
    let left_files = md_files_by_stem(wiki, left);
    let right_files = md_files_by_stem(wiki, right);
    let unpaired =
        |files: &HashMap<String, PathBuf>, others: &HashMap<String, PathBuf>, other_dir: &str| {
            files
                .iter()
                .filter(|(stem, _)| !others.contains_key(*stem))
                .map(|(stem, path)| {
                    Finding::new(
                        path,
                        "missing-mirror",
                        format!("has no {other_dir}/{stem}.md"),
                    )
                })
                .collect::<Vec<_>>()
        };
    let mut findings = unpaired(&left_files, &right_files, right);
    findings.extend(unpaired(&right_files, &left_files, left));
    Ok(findings)
}

/// Scannable Markdown files under `dir`, by filename stem, as paths relative
/// to the wiki root.
fn md_files_by_stem(wiki: &Wiki, dir: &str) -> HashMap<String, PathBuf> {
    let dir = wiki.root().path().join(dir);
    wiki.scannable_files()
        .iter()
        .filter(|path| path.starts_with(&dir))
        .filter_map(|path| {
            let stem = path.file_stem()?.to_str()?.to_owned();
            Some((stem, wiki.rel_path(path).to_path_buf()))
        })
        .collect()
}

/// Pre-loaded match directory data to avoid re-walking per citation capture.
enum MatchDirCache {
    Contents(Vec<String>),
    /// Stems stored lowercase for O(1) case-insensitive lookup.
    Stems(HashSet<String>),
}

impl MatchDirCache {
    fn load(wiki: &Wiki, dir: &Path, mode: MatchMode) -> Result<Self, WikiError> {
        if !dir.is_dir() {
            return Ok(match mode {
                MatchMode::Content => Self::Contents(Vec::new()),
                MatchMode::Filename => Self::Stems(HashSet::new()),
            });
        }
        let mut contents = Vec::new();
        let mut stems = HashSet::new();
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
        let document = wiki.file(&page.file_path)?;
        for cap in regex.captures_iter(document.source()) {
            let Some(id) = cap.name("id") else {
                continue;
            };
            if !cache.contains(id.as_str()) {
                findings.push(
                    Finding::new(
                        page.rel_path,
                        name,
                        format!(
                            "references '{}' but no matching page in {match_in}",
                            id.as_str()
                        ),
                    )
                    .at(document.location(id.start())),
                );
            }
        }
    }

    Ok(findings)
}
