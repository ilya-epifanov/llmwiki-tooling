//! Regex rules matched within chosen regions of a page: `citation-pattern`
//! and `forbidden-pattern`.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use regex_lite::Regex;

use crate::check::{Finding, scope};
use crate::config::{MatchMode, Scope};
use crate::error::WikiError;
use crate::markdown_document::{MarkdownDocument, RegionKind};
use crate::wiki::Wiki;

/// One match of a rule pattern.
struct PatternMatch {
    /// Source the match covers; it may span a soft line break.
    source: Range<usize>,
    /// The matched text, with a soft line break read as one space.
    text: String,
    /// The `id` capture group, if the pattern has one and it matched.
    id: Option<String>,
}

/// Matches of `regex` in the `regions` of `document`, or anywhere in its
/// source when `regions` is `None`.
fn find_matches(
    document: &MarkdownDocument,
    regex: &Regex,
    regions: Option<&[RegionKind]>,
) -> Vec<PatternMatch> {
    let id_of =
        |captures: &regex_lite::Captures<'_>| captures.name("id").map(|id| id.as_str().to_owned());
    let Some(regions) = regions else {
        return regex
            .captures_iter(document.source())
            .map(|captures| {
                let whole = captures.get(0).expect("group 0 always matches");
                PatternMatch {
                    source: whole.range(),
                    text: whole.as_str().to_owned(),
                    id: id_of(&captures),
                }
            })
            .collect();
    };
    document
        .text_runs()
        .iter()
        .filter(|run| regions.contains(&run.kind))
        .flat_map(|run| {
            regex.captures_iter(run.text()).map(move |captures| {
                let whole = captures.get(0).expect("group 0 always matches");
                PatternMatch {
                    source: run.source_range(whole.range()),
                    text: whole.as_str().to_owned(),
                    id: id_of(&captures),
                }
            })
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

pub(crate) fn run_citation_pattern(
    wiki: &Wiki,
    name: &str,
    scope: &Scope,
    pattern: &str,
    regions: Option<&[RegionKind]>,
    match_in: &str,
    match_mode: MatchMode,
) -> Result<Vec<Finding>, WikiError> {
    let regex = Regex::new(pattern).expect("regex pre-validated at config load");
    let match_dir = wiki.root().path().join(match_in);
    let cache = MatchDirCache::load(wiki, &match_dir, match_mode)?;

    let mut findings = Vec::new();
    for page in scope::select(wiki, scope)? {
        let document = wiki.file(&page.file_path)?;
        for found in find_matches(document, &regex, regions) {
            let Some(id) = found.id else {
                continue;
            };
            if !cache.contains(&id) {
                findings.push(
                    Finding::new(
                        page.rel_path,
                        name,
                        format!("references '{id}' but no matching page in {match_in}"),
                    )
                    .at(document.location(found.source.start)),
                );
            }
        }
    }
    Ok(findings)
}

pub(crate) fn run_forbidden_pattern(
    wiki: &Wiki,
    name: &str,
    scope: &Scope,
    pattern: &str,
    regions: &[RegionKind],
    message: &str,
) -> Result<Vec<Finding>, WikiError> {
    let regex = Regex::new(pattern).expect("regex pre-validated at config load");
    let mut findings = Vec::new();
    for page in scope::select(wiki, scope)? {
        let document = wiki.file(&page.file_path)?;
        for found in find_matches(document, &regex, Some(regions)) {
            findings.push(
                Finding::new(
                    page.rel_path,
                    name,
                    format!("\"{}\": {message}", found.text),
                )
                .at(document.location(found.source.start)),
            );
        }
    }
    Ok(findings)
}
