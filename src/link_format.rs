use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

use crate::config::ReferenceStyle;
use crate::error::WikiError;
use crate::markdown_document::MarkdownReferenceDefinition;
use crate::markdown_links;
use crate::mention::BareMention;
use crate::page::{InternalLinkOccurrence, LinkFragment, LinkStyle, PageId};
use crate::splice;
use crate::wiki::Wiki;

pub(crate) struct FormatOutcome {
    pub edits: Vec<(Range<usize>, String)>,
    pub skipped: usize,
}

/// A link to render: the source range it replaces, its link text, and its target.
struct ResolvedLink {
    byte_range: Range<usize>,
    display_text: String,
    /// Spelling of the target's stem or alias that `display_text` names, if any.
    name: Option<String>,
    /// Source character right after `byte_range`.
    next_char: Option<char>,
    page: PageId,
    target_path: PathBuf,
    display_name: String,
    fragment: Option<LinkFragment>,
}

impl ResolvedLink {
    fn new(
        wiki: &Wiki,
        source: &str,
        byte_range: Range<usize>,
        display_text: String,
        page: &PageId,
        target_path: &Path,
        fragment: Option<LinkFragment>,
    ) -> Self {
        Self {
            name: fragment
                .is_none()
                .then(|| wiki.link_name(page, &display_text).map(str::to_owned))
                .flatten(),
            next_char: source[byte_range.end..].chars().next(),
            byte_range,
            display_text,
            page: page.clone(),
            target_path: target_path.to_path_buf(),
            display_name: wiki.display_name(page).unwrap_or(page.as_str()).to_owned(),
            fragment,
        }
    }
}

/// A reference definition links can use: one already in the document, or one
/// to append.
struct GeneratedDefinition {
    key: (PageId, Option<LinkFragment>),
    label: String,
    destination: String,
    existing: bool,
}

pub(crate) fn format_document(wiki: &Wiki, file_path: &Path) -> Result<FormatOutcome, WikiError> {
    let document = wiki.file(file_path)?;
    let source = document.source();
    let mut skipped = 0;
    let mut resolved = Vec::new();
    let mut converted_reference_labels = Vec::new();

    for link in document.internal_links().iter().filter(|link| !link.embed) {
        let Some((page, target_path)) = wiki.resolve_internal_link(file_path, link) else {
            skipped += 1;
            continue;
        };
        if wiki.config().linking.link_style == LinkStyle::Obsidian
            && !wiki
                .find(page.as_str())
                .is_some_and(|(_, name_target)| name_target == target_path)
        {
            skipped += 1;
            continue;
        }
        let Some(fragment) = canonical_fragment(wiki, target_path, link)? else {
            skipped += 1;
            continue;
        };
        converted_reference_labels.extend(link.reference_label.clone());
        resolved.push(ResolvedLink::new(
            wiki,
            source,
            link.byte_range.clone(),
            link.display_text.clone(),
            page,
            target_path,
            fragment,
        ));
    }

    let target_counts = count_targets(resolved.iter().map(|link| &link.page));
    let reference_uses = reference_use_labels(source);
    let removable_definitions = document
        .reference_definitions()
        .iter()
        .filter(|definition| {
            let total = reference_uses
                .iter()
                .filter(|label| reference_labels_match(label, &definition.label))
                .count();
            total > 0
                && total
                    == converted_reference_labels
                        .iter()
                        .filter(|label| reference_labels_match(label, &definition.label))
                        .count()
        })
        .collect::<Vec<_>>();
    let (mut definitions, mut reserved_labels) = kept_definitions(
        wiki,
        file_path,
        document
            .reference_definitions()
            .iter()
            .filter(|definition| {
                !removable_definitions
                    .iter()
                    .any(|removed| removed.byte_range == definition.byte_range)
            }),
    );
    let mut edits = Vec::new();
    for link in &resolved {
        let replacement = render_link(
            file_path,
            wiki,
            link,
            &target_counts,
            &mut definitions,
            &mut reserved_labels,
        );
        if source[link.byte_range.clone()] != replacement {
            edits.push((link.byte_range.clone(), replacement));
        }
    }

    for definition in removable_definitions {
        edits.push((definition_line_range(source, definition), String::new()));
    }

    append_definitions(source, &mut edits, &definitions);

    if splice::apply(source, &edits) == source {
        edits.clear();
    }
    Ok(FormatOutcome { edits, skipped })
}

pub(crate) fn format_mentions(
    wiki: &Wiki,
    file_path: &Path,
    mentions: &[BareMention],
) -> Result<Vec<(Range<usize>, String)>, WikiError> {
    let document = wiki.file(file_path)?;
    let source = document.source();
    let links = mentions
        .iter()
        .map(|mention| {
            ResolvedLink::new(
                wiki,
                source,
                mention.link_range(source, document.unresolved_references()),
                // The matched prose stays as the link text; it may differ from
                // the page name in case or be an alias.
                mention.text(source).to_owned(),
                &mention.page,
                wiki.get(&mention.page)
                    .expect("autolink candidate remains a managed page"),
                None,
            )
        })
        .collect::<Vec<_>>();
    let existing_targets = document
        .internal_links()
        .iter()
        .filter_map(|link| wiki.resolve_internal_link(file_path, link))
        .map(|(page, _)| page);
    let target_counts = count_targets(existing_targets.chain(links.iter().map(|link| &link.page)));
    let (mut definitions, mut reserved_labels) =
        kept_definitions(wiki, file_path, document.reference_definitions().iter());
    let mut edits = links
        .iter()
        .map(|link| {
            let replacement = render_link(
                file_path,
                wiki,
                link,
                &target_counts,
                &mut definitions,
                &mut reserved_labels,
            );
            (link.byte_range.clone(), replacement)
        })
        .collect::<Vec<_>>();
    append_definitions(source, &mut edits, &definitions);
    Ok(edits)
}

/// Definitions that stay in the document: those pointing at a page without a
/// fragment become reusable entries, and every label stays reserved.
fn kept_definitions<'a>(
    wiki: &Wiki,
    file_path: &Path,
    kept: impl Iterator<Item = &'a MarkdownReferenceDefinition>,
) -> (Vec<GeneratedDefinition>, Vec<String>) {
    let mut definitions = Vec::new();
    let mut labels = Vec::new();
    for definition in kept {
        labels.push(definition.label.clone());
        if definition.destination.contains('#') {
            continue;
        }
        if let Some((page, _)) = wiki.resolve_path(file_path, &definition.destination) {
            definitions.push(GeneratedDefinition {
                key: (page.clone(), None),
                label: definition.label.clone(),
                destination: definition.destination.clone(),
                existing: true,
            });
        }
    }
    (definitions, labels)
}

fn count_targets<'a>(pages: impl Iterator<Item = &'a PageId>) -> HashMap<PageId, usize> {
    pages.fold(HashMap::new(), |mut counts, page| {
        *counts.entry(page.clone()).or_insert(0) += 1;
        counts
    })
}

/// Render `link` in the configured style. Markdown links switch to Reference
/// style once their target reaches the configured threshold in the document.
fn render_link(
    file_path: &Path,
    wiki: &Wiki,
    link: &ResolvedLink,
    target_counts: &HashMap<PageId, usize>,
    definitions: &mut Vec<GeneratedDefinition>,
    reserved_labels: &mut Vec<String>,
) -> String {
    match wiki.config().linking.link_style {
        LinkStyle::Obsidian => obsidian_link(link),
        LinkStyle::Markdown => match wiki.config().linking.reference_links {
            Some(references) if target_counts[&link.page] >= references.threshold.get() => {
                reference_link(
                    file_path,
                    wiki,
                    link,
                    references.style,
                    definitions,
                    reserved_labels,
                )
            }
            _ => inline_markdown_link(file_path, wiki, link),
        },
    }
}

fn append_definitions(
    source: &str,
    edits: &mut Vec<(Range<usize>, String)>,
    definitions: &[GeneratedDefinition],
) {
    let footer = definitions
        .iter()
        .filter(|definition| !definition.existing)
        .map(|definition| {
            format!(
                "[{}]: {}\n",
                escape_reference_label(&definition.label),
                definition.destination
            )
        })
        .collect::<String>();
    if footer.is_empty() {
        return;
    }
    let without_definitions = splice::apply(source, edits);
    let separator = if without_definitions.ends_with("\n\n") {
        ""
    } else if without_definitions.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    edits.push((source.len()..source.len(), format!("{separator}{footer}")));
}

fn canonical_fragment(
    wiki: &Wiki,
    target_path: &Path,
    link: &InternalLinkOccurrence,
) -> Result<Option<Option<LinkFragment>>, WikiError> {
    let Some(fragment) = &link.fragment else {
        return Ok(Some(None));
    };
    let document = wiki.file(&wiki.abs_path(target_path))?;
    match fragment {
        LinkFragment::Heading(fragment) => {
            let heading = document.resolve_heading(fragment, link.style);
            if wiki.config().linking.link_style == LinkStyle::Obsidian
                && link.style == LinkStyle::Markdown
                && heading.is_some_and(|resolved| {
                    document
                        .headings()
                        .iter()
                        .find(|candidate| candidate.text.eq_ignore_ascii_case(&resolved.text))
                        .is_some_and(|first| first.byte_range != resolved.byte_range)
                })
            {
                return Ok(None);
            }
            Ok(heading.map(|heading| Some(LinkFragment::Heading(heading.text.clone()))))
        }
        LinkFragment::Block(block) => Ok(document
            .block_ids()
            .iter()
            .any(|candidate| candidate == block)
            .then(|| Some(LinkFragment::Block(block.clone())))),
    }
}

fn obsidian_link(link: &ResolvedLink) -> String {
    let target = logical_label(&link.display_name, link.fragment.as_ref());
    if link.display_text == link.display_name && link.fragment.is_none() {
        format!("[[{target}]]")
    } else {
        format!("[[{target}|{}]]", link.display_text)
    }
}

fn inline_markdown_link(file_path: &Path, wiki: &Wiki, link: &ResolvedLink) -> String {
    format!(
        "[{}]({})",
        link.display_text,
        markdown_destination(file_path, wiki, link)
    )
}

fn reference_link(
    file_path: &Path,
    wiki: &Wiki,
    link: &ResolvedLink,
    style: ReferenceStyle,
    definitions: &mut Vec<GeneratedDefinition>,
    reserved_labels: &mut Vec<String>,
) -> String {
    let key = (link.page.clone(), link.fragment.clone());
    let shortcut_label = match style {
        ReferenceStyle::Shortcut => link.name.as_deref().and_then(|name| {
            claim_label(
                name,
                &key,
                file_path,
                wiki,
                link,
                definitions,
                reserved_labels,
            )
        }),
        ReferenceStyle::Full => None,
    };
    let label = shortcut_label.unwrap_or_else(|| {
        definitions
            .iter()
            .find(|definition| definition.key == key)
            .map(|definition| definition.label.clone())
            .unwrap_or_else(|| {
                let label = unique_reference_label(
                    logical_label(&link.display_name, link.fragment.as_ref()),
                    reserved_labels,
                );
                reserved_labels.push(label.clone());
                definitions.push(GeneratedDefinition {
                    key,
                    label: label.clone(),
                    destination: markdown_destination(file_path, wiki, link),
                    existing: false,
                });
                label
            })
    });
    reference_text(&link.display_text, &label, link.next_char)
}

/// Label `name` for links to `key`: reuse its definition, or add one if the
/// label is free. `None` if `name` already labels a different target.
fn claim_label(
    name: &str,
    key: &(PageId, Option<LinkFragment>),
    file_path: &Path,
    wiki: &Wiki,
    link: &ResolvedLink,
    definitions: &mut Vec<GeneratedDefinition>,
    reserved_labels: &mut Vec<String>,
) -> Option<String> {
    if let Some(definition) = definitions
        .iter()
        .find(|definition| reference_labels_match(&definition.label, name))
    {
        return (definition.key == *key).then(|| definition.label.clone());
    }
    if reserved_labels
        .iter()
        .any(|label| reference_labels_match(label, name))
    {
        return None;
    }
    reserved_labels.push(name.to_owned());
    definitions.push(GeneratedDefinition {
        key: key.clone(),
        label: name.to_owned(),
        destination: markdown_destination(file_path, wiki, link),
        existing: false,
    });
    Some(name.to_owned())
}

/// Reference link source for `text` using `label`. Text that matches the label
/// uses the shortcut form `[text]`, or the collapsed form `[text][]` when the
/// next character would make `[text]` parse as a different construct:
/// `(` an inline link, `[` a full reference, `:` a definition.
fn reference_text(text: &str, label: &str, next_char: Option<char>) -> String {
    if !reference_labels_match(label, text) {
        return format!("[{text}][{}]", escape_reference_label(label));
    }
    if matches!(next_char, Some('(' | '[' | ':')) {
        format!("[{text}][]")
    } else {
        format!("[{text}]")
    }
}

fn markdown_destination(file_path: &Path, wiki: &Wiki, link: &ResolvedLink) -> String {
    let mut destination = markdown_page_destination(file_path, wiki, &link.target_path);
    if let Some(fragment) = &link.fragment {
        destination.push('#');
        match fragment {
            LinkFragment::Heading(heading) => {
                let document = wiki
                    .file(&wiki.abs_path(&link.target_path))
                    .expect("resolved target remains readable");
                let anchor = document
                    .resolve_heading(heading, LinkStyle::Obsidian)
                    .and_then(|heading| document.markdown_anchor(heading))
                    .unwrap_or_else(|| crate::page::github_heading_anchor(heading));
                destination.push_str(&anchor);
            }
            LinkFragment::Block(block) => {
                destination.push('^');
                destination.push_str(block.as_str());
            }
        }
    }
    destination
}

fn markdown_page_destination(file_path: &Path, wiki: &Wiki, target_path: &Path) -> String {
    let source_parent = wiki
        .rel_path(file_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let path = markdown_links::relative_path(source_parent, target_path)
        .to_string_lossy()
        .replace('\\', "/");
    markdown_links::encode_url_path(&path)
}

fn logical_label(display_name: &str, fragment: Option<&LinkFragment>) -> String {
    let mut label = display_name.to_owned();
    if let Some(fragment) = fragment {
        label.push('#');
        match fragment {
            LinkFragment::Heading(heading) => label.push_str(heading),
            LinkFragment::Block(block) => {
                label.push('^');
                label.push_str(block.as_str());
            }
        }
    }
    label
}

fn unique_reference_label(base: String, reserved: &[String]) -> String {
    if !reserved
        .iter()
        .any(|label| reference_labels_match(label, &base))
    {
        return base;
    }
    for suffix in 2.. {
        let candidate = format!("{base}-{suffix}");
        if !reserved
            .iter()
            .any(|label| reference_labels_match(label, &candidate))
        {
            return candidate;
        }
    }
    unreachable!()
}

fn reference_labels_match(left: &str, right: &str) -> bool {
    // ponytail: pairwise parser lookups are enough for document-sized label sets;
    // retain normalized keys if repositories reach thousands of definitions.
    let source = format!("[{}]: /target\n", escape_reference_label(left));
    Parser::new(&source)
        .reference_definitions()
        .get(right)
        .is_some()
}

fn escape_reference_label(label: &str) -> String {
    label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn reference_use_labels(source: &str) -> Vec<String> {
    Parser::new_ext(source, Options::ENABLE_WIKILINKS)
        .filter_map(|event| match event {
            Event::Start(Tag::Link { link_type, id, .. })
            | Event::Start(Tag::Image { link_type, id, .. })
                if matches!(
                    link_type,
                    LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut
                ) =>
            {
                Some(id.to_string())
            }
            _ => None,
        })
        .collect()
}

fn definition_line_range(source: &str, definition: &MarkdownReferenceDefinition) -> Range<usize> {
    let mut end = definition.byte_range.end;
    if source[end..].starts_with("\r\n") {
        end += 2;
    } else if source[end..].starts_with('\n') {
        end += 1;
    }
    definition.byte_range.start..end
}
