//! Checks of internal links: broken links, orphans, index coverage and bare
//! mentions.

use std::collections::HashSet;
use std::path::Path;

use crate::check::Finding;
use crate::error::WikiError;
use crate::link_index::LinkIndex;
use crate::mention::{AutolinkMatcher, BareMention};
use crate::page::PageId;
use crate::wiki::Wiki;

/// Broken links in managed files, or in unmanaged files.
pub(crate) fn broken_links(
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
        let document = wiki.file(&broken.source_path)?;
        findings.push(
            Finding::new(
                wiki.rel_path(&broken.source_path),
                tag,
                document.text(&broken.link.span).trim().to_owned(),
            )
            .at(document.location(document.source_offset(&broken.link.span)))
            .with_detail(broken.reason.to_string()),
        );
    }
    Ok(findings)
}

pub(crate) fn orphan_pages(wiki: &Wiki, link_index: &LinkIndex) -> Vec<Finding> {
    link_index
        .orphans(wiki)
        .iter()
        .filter_map(|page_id| wiki.get(page_id))
        .map(|rel_path| {
            Finding::new(
                rel_path,
                "orphan",
                "has no inbound internal links".to_owned(),
            )
        })
        .collect()
}

pub(crate) fn index_coverage(wiki: &Wiki, index_path: &Path) -> Result<Vec<Finding>, WikiError> {
    let referenced: HashSet<PageId> = wiki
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
                rel_path,
                "not-in-index",
                "is not listed in index".to_owned(),
            )
        })
        .collect())
}

/// Bare mentions of autolink terms in one scannable file. A page's mentions of
/// its own name and aliases are not bare mentions.
pub(crate) fn bare_mentions_in_file(
    wiki: &Wiki,
    matcher: &AutolinkMatcher,
    file_path: &Path,
) -> Result<Vec<BareMention>, WikiError> {
    let document = wiki.file(file_path)?;
    let self_page = PageId::from_path(file_path).unwrap_or_else(|| PageId::from(""));
    Ok(matcher.find_bare_mentions(document.source(), document.classified_ranges(), &self_page))
}

/// Bare mentions in every scannable file, managed or not.
pub(crate) fn bare_mentions(wiki: &Wiki) -> Result<Vec<Finding>, WikiError> {
    let matcher = AutolinkMatcher::new(wiki.autolink_terms()?);
    let mut findings = Vec::new();
    for file_path in wiki.scannable_files() {
        let document = wiki.file(file_path)?;
        for mention in bare_mentions_in_file(wiki, &matcher, file_path)? {
            let target = wiki
                .display_name(&mention.page)
                .unwrap_or(mention.page.as_str());
            findings.push(
                Finding::new(
                    wiki.rel_path(file_path),
                    "bare-mention",
                    format!(
                        "\"{}\" should link to {target}",
                        mention.text(document.source())
                    ),
                )
                .at(document.location(mention.byte_range.start)),
            );
        }
    }
    Ok(findings)
}
