//! Keep links pointing at the same page or heading after it changes name or
//! place.
//!
//! Every edit goes to where a destination is written: inside an Obsidian or
//! inline Markdown link, or in a reference definition shared by its uses.
//! Links are selected by resolving them, so external URLs, broken links and
//! links that name a page by alias are left alone.

use std::path::{Path, PathBuf};

use crate::error::WikiError;
use crate::markdown_document::MarkdownDocument;
use crate::markdown_links::{
    decode_url_path, is_relative_md_path, markdown_url, normalize_path, relative_path,
};
use crate::page::{
    Heading, InternalLinkOccurrence, InternalLinkTarget, LinkStyle, PageId, github_heading_anchors,
};
use crate::text_span::{Edits, TextSpan};
use crate::wiki::Wiki;

/// A page moving to a new path. A new filename stem renames the page.
pub(crate) struct PageMove {
    pub page: PageId,
    /// Absolute path before the move.
    pub from: PathBuf,
    /// Absolute path after the move.
    pub to: PathBuf,
}

/// Edits to the file at `file_path` that keep its links to `moved` working.
/// When `file_path` is the moved page, its relative Markdown links are
/// rebased onto the new location.
pub(crate) fn retarget_page(
    wiki: &Wiki,
    file_path: &Path,
    moved: &PageMove,
) -> Result<Edits, WikiError> {
    let document = wiki.file(file_path)?;
    let new_stem = moved
        .to
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("page paths have UTF-8 stems");
    let moves_this_file = file_path == moved.from;
    let renames_page = PageId::from(new_stem) != moved.page;
    let mut edits = Vec::new();
    for destination in destinations(document) {
        let replacement = match destination.style {
            LinkStyle::Obsidian => {
                // Links naming the page by alias keep working unchanged.
                if !renames_page || PageId::from(destination.page) != moved.page {
                    continue;
                }
                let link = destination
                    .link
                    .expect("Obsidian destinations belong to a link");
                if link.display_text == new_stem {
                    // `[[Old|New]]` would become `[[New|New]]`; drop the alias.
                    let text = document.text(&link.span);
                    let prefix = &text[..text.find("[[").expect("Obsidian link markup") + 2];
                    let fragment = destination
                        .fragment
                        .map(|f| format!("#{f}"))
                        .unwrap_or_default();
                    edits.push((link.span.clone(), format!("{prefix}{new_stem}{fragment}]]")));
                    continue;
                }
                edits.push((destination.page_span(), new_stem.to_owned()));
                continue;
            }
            LinkStyle::Markdown if moves_this_file => rebased_destination(&destination, moved),
            LinkStyle::Markdown => {
                let points_at_moved = wiki
                    .resolve_target(file_path, &destination.target())
                    .is_some_and(|(_, path)| wiki.abs_path(path) == moved.from);
                points_at_moved.then(|| {
                    let parent = file_path.parent().unwrap_or_else(|| Path::new(""));
                    markdown_url(&relative_path(parent, &moved.to), destination.fragment)
                })
            }
        };
        if let Some(replacement) = replacement
            && replacement != destination.text
        {
            edits.push((destination.span, replacement));
        }
    }
    Ok(edits)
}

/// A relative Markdown destination in the moved page, written from its new
/// location. Unchanged when the page stays in its folder and the destination
/// is not the page itself.
fn rebased_destination(destination: &Destination<'_>, moved: &PageMove) -> Option<String> {
    if !is_relative_md_path(destination.page) {
        return None;
    }
    let old_parent = moved.from.parent().unwrap_or_else(|| Path::new(""));
    let new_parent = moved.to.parent().unwrap_or_else(|| Path::new(""));
    let target = normalize_path(old_parent.join(decode_url_path(destination.page)?));
    if target == moved.from {
        return Some(markdown_url(
            &relative_path(new_parent, &moved.to),
            destination.fragment,
        ));
    }
    (old_parent != new_parent)
        .then(|| markdown_url(&relative_path(new_parent, &target), destination.fragment))
}

/// Edits to the file at `file_path` that keep its heading links working after
/// headings named `old_name` become `new_name` in every file `renamed_in`
/// accepts (by wiki-relative path). Only fragments change. Markdown anchors
/// of later duplicate headings shift too, and are updated.
pub(crate) fn retarget_headings(
    wiki: &Wiki,
    file_path: &Path,
    old_name: &str,
    new_name: &str,
    renamed_in: &dyn Fn(&Path) -> bool,
) -> Result<Edits, WikiError> {
    let document = wiki.file(file_path)?;
    let mut edits = Vec::new();
    for destination in destinations(document) {
        let Some(fragment) = destination.fragment else {
            continue;
        };
        if fragment.starts_with('^') {
            continue;
        }
        let Some((_, target_path)) = wiki.resolve_target(file_path, &destination.target()) else {
            continue;
        };
        if !renamed_in(target_path) {
            continue;
        }
        let target = wiki.file(&wiki.abs_path(target_path))?;
        let Some(heading) = target.resolve_heading(fragment, destination.style) else {
            continue;
        };
        let replacement = match destination.style {
            LinkStyle::Obsidian => heading
                .text
                .eq_ignore_ascii_case(old_name)
                .then(|| new_name.to_owned()),
            LinkStyle::Markdown => renamed_anchor(target.headings(), heading, old_name, new_name),
        };
        if let Some(replacement) = replacement
            && replacement != fragment
        {
            edits.push((destination.fragment_span(), replacement));
        }
    }
    Ok(edits)
}

/// The GitHub anchor `heading` gets once headings named `old_name` are renamed.
fn renamed_anchor(
    headings: &[Heading],
    heading: &Heading,
    old_name: &str,
    new_name: &str,
) -> Option<String> {
    let renamed = headings
        .iter()
        .map(|candidate| Heading {
            text: if candidate.text.eq_ignore_ascii_case(old_name) {
                new_name.to_owned()
            } else {
                candidate.text.clone()
            },
            ..candidate.clone()
        })
        .collect::<Vec<_>>();
    headings
        .iter()
        .zip(github_heading_anchors(&renamed))
        .find(|(candidate, _)| candidate.byte_range == heading.byte_range)
        .map(|(_, anchor)| anchor)
}

/// A destination as written: `page#fragment`.
struct Destination<'a> {
    style: LinkStyle,
    span: TextSpan,
    text: &'a str,
    page: &'a str,
    fragment: Option<&'a str>,
    /// The link holding the destination; `None` for a reference definition.
    link: Option<&'a InternalLinkOccurrence>,
}

impl Destination<'_> {
    fn target(&self) -> InternalLinkTarget {
        match self.style {
            LinkStyle::Obsidian => InternalLinkTarget::PageName(PageId::from(self.page)),
            LinkStyle::Markdown => InternalLinkTarget::Path(self.page.to_owned()),
        }
    }

    fn page_span(&self) -> TextSpan {
        self.span.sub(0..self.page.len())
    }

    fn fragment_span(&self) -> TextSpan {
        self.span.sub(self.page.len() + 1..self.text.len())
    }
}

/// Destinations written in links and in reference definitions.
fn destinations(document: &MarkdownDocument) -> impl Iterator<Item = Destination<'_>> {
    let in_links = document.internal_links().iter().filter_map(|link| {
        let span = link.destination.clone()?;
        Some((link.style, span, Some(link)))
    });
    let in_definitions = document
        .reference_definitions()
        .iter()
        .filter_map(|definition| {
            let range = definition.destination_range.clone()?;
            Some((LinkStyle::Markdown, TextSpan::Source(range), None))
        });
    in_links.chain(in_definitions).map(|(style, span, link)| {
        let text = document.text(&span);
        let (page, fragment) = text
            .split_once('#')
            .map_or((text, None), |(page, fragment)| (page, Some(fragment)));
        Destination {
            style,
            span,
            text,
            page,
            fragment,
            link,
        }
    })
}
