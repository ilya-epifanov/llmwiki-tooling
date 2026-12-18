use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

use super::{MarkdownReferenceDefinition, RegionKind, TextRegion, TextRun};
use crate::markdown_links;
use crate::page::{
    BlockId, Heading, InternalLinkOccurrence, InternalLinkTarget, LinkFragment, LinkStyle, PageId,
};

fn parser_options() -> Options {
    Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_HEADING_ATTRIBUTES
}

/// Builds text runs from parser events; see [`TextRun`].
struct RunBuilder<'a> {
    source: &'a str,
    runs: Vec<TextRun>,
    open: Option<TextRun>,
    /// A soft break was seen since the open run's last text.
    soft_break: bool,
}

impl<'a> RunBuilder<'a> {
    fn text(&mut self, kind: RegionKind, range: Range<usize>) {
        let text = &self.source[range.clone()];
        match &mut self.open {
            Some(run) if run.kind == kind => {
                let separator = if std::mem::take(&mut self.soft_break) {
                    " "
                } else {
                    ""
                };
                run.push(separator, text, range);
            }
            _ => {
                self.close();
                self.open = Some(TextRun::new(kind, text, range));
            }
        }
    }

    fn soft_break(&mut self) {
        self.soft_break = self.open.is_some();
    }

    fn close(&mut self) {
        self.soft_break = false;
        self.runs.extend(self.open.take());
    }

    /// A standalone run, such as a code span.
    fn single(&mut self, kind: RegionKind, range: Range<usize>) {
        self.close();
        if !range.is_empty() {
            self.runs
                .push(TextRun::new(kind, &self.source[range.clone()], range));
        }
    }
}

/// The source's text runs in source order.
pub(super) fn extract_text_runs(source: &str) -> Vec<TextRun> {
    let mut builder = RunBuilder {
        source,
        runs: Vec::new(),
        open: None,
        soft_break: false,
    };
    let parser = Parser::new_ext(source, parser_options());
    let definition_destinations = parser
        .reference_definitions()
        .iter()
        .filter_map(|(_, definition)| {
            reference_definition_destination_range(source, definition.span.clone())
        })
        .collect::<Vec<_>>();
    // For each open tag, the region its text belongs to. `None` marks image
    // alt text and embeds, which belong to no region. The innermost tag wins.
    let mut contexts: Vec<Option<RegionKind>> = Vec::new();
    let mut links = OpenLinks::default();

    for (event, range) in parser.into_offset_iter() {
        if let Some(destination) = links.observe(source, &event, &range) {
            builder.single(RegionKind::LinkDestination, destination);
        }
        let current = contexts.last().copied().unwrap_or(Some(RegionKind::Prose));
        match event {
            Event::Text(_) | Event::Html(_) => {
                if let Some(kind) = current {
                    builder.text(kind, range);
                }
            }
            Event::SoftBreak => builder.soft_break(),
            Event::Code(content) => {
                builder.close();
                builder.runs.extend(code_span_run(source, range, &content));
            }
            Event::InlineHtml(_) => builder.single(RegionKind::Html, range),
            Event::Start(tag) => {
                builder.close();
                if let Some(target) = hidden_wikilink_target(source, &range, &tag) {
                    builder.single(RegionKind::LinkDestination, target);
                }
                contexts.push(match tag {
                    Tag::MetadataBlock(_) => Some(RegionKind::Frontmatter),
                    Tag::Heading { .. } => Some(RegionKind::Heading),
                    Tag::CodeBlock(_) => Some(RegionKind::CodeBlock),
                    Tag::HtmlBlock => Some(RegionKind::Html),
                    // An autolink and `[[Page]]` show their destination.
                    Tag::Link {
                        link_type:
                            LinkType::Autolink
                            | LinkType::Email
                            | LinkType::WikiLink { has_pothole: false },
                        ..
                    } => Some(RegionKind::LinkDestination),
                    Tag::Link { .. } => Some(RegionKind::LinkText),
                    Tag::Image { .. } => None,
                    _ => current,
                });
            }
            Event::End(_) => {
                builder.close();
                contexts.pop();
            }
            _ => builder.close(),
        }
    }
    builder.close();
    let mut runs = builder.runs;
    runs.extend(
        definition_destinations
            .into_iter()
            .map(|range| TextRun::new(RegionKind::LinkDestination, &source[range.clone()], range)),
    );
    runs.sort_by_key(|run| run.pieces[0].source.start);
    runs
}

/// Source range of an Obsidian target that the link's text does not show:
/// the `Page` of `[[Page|text]]`, or of an embed `![[Page]]`.
fn hidden_wikilink_target(
    source: &str,
    range: &Range<usize>,
    tag: &Tag<'_>,
) -> Option<Range<usize>> {
    let (Tag::Link {
        link_type: LinkType::WikiLink { has_pothole: true },
        dest_url,
        ..
    }
    | Tag::Image {
        link_type: LinkType::WikiLink { .. },
        dest_url,
        ..
    }) = tag
    else {
        return None;
    };
    let within = wikilink_destination_range(&source[range.clone()], dest_url)?;
    Some(range.start + within.start..range.start + within.end)
}

/// The links and images open at a point of an event stream, each with where
/// its text ends so far. An inline destination is written right after the
/// text's closing `](`; the text can hold a `](` of its own, as in
/// `[![badge](b.png)](x.md)`, so only event ranges tell where it ends.
#[derive(Default)]
struct OpenLinks(Vec<OpenLink>);

struct OpenLink {
    text_end: usize,
    /// The parsed destination of an inline link or image.
    inline_destination: Option<String>,
}

impl OpenLinks {
    /// Observe the next event. Returns the source range of an inline link's
    /// or image's destination when the event ends one.
    fn observe(
        &mut self,
        source: &str,
        event: &Event<'_>,
        range: &Range<usize>,
    ) -> Option<Range<usize>> {
        let ended = match event {
            Event::End(TagEnd::Link | TagEnd::Image) => self.0.pop(),
            _ => None,
        };
        if let Some(open) = self.0.last_mut() {
            open.text_end = open.text_end.max(range.end);
        }
        let (opener, link_type, dest_url) = match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => ("[", link_type, dest_url),
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                ..
            }) => ("![", link_type, dest_url),
            _ => {
                let ended = ended?;
                return inline_destination_range(
                    source,
                    ended.text_end,
                    ended.inline_destination.as_deref()?,
                );
            }
        };
        self.0.push(OpenLink {
            text_end: range.start + opener.len(),
            inline_destination: (*link_type == LinkType::Inline).then(|| dest_url.to_string()),
        });
        None
    }
}

/// The run of the code span at `range`, whose content as CommonMark reads it
/// is `content`: line endings read as spaces and one padding space is
/// stripped from each side. Each character of `content` maps to the source
/// character it was read from.
fn code_span_run(source: &str, range: Range<usize>, content: &str) -> Option<TextRun> {
    let fence = source[range.clone()].len() - source[range.clone()].trim_start_matches('`').len();
    let range = range.start + fence..range.end - fence;
    let mut run: Option<TextRun> = None;
    let mut at = range.start;
    let mut text = [0; 4];
    for character in content.chars() {
        // Skip a padding space, or the container markers after a line ending,
        // up to the source of `character`. A space may be read from
        // a line ending.
        let source_character = loop {
            let Some(next) = source[at..range.end].chars().next() else {
                return run;
            };
            if next == character || (character == ' ' && matches!(next, '\n' | '\r')) {
                break next;
            }
            at += next.len_utf8();
        };
        let piece = at..at + source_character.len_utf8();
        at = piece.end;
        let text = character.encode_utf8(&mut text);
        match &mut run {
            Some(run) => run.push("", text, piece),
            None => run = Some(TextRun::new(RegionKind::InlineCode, text, piece)),
        }
    }
    run
}

/// Source spans of shortcut (`[text]`) and collapsed (`[text][]`) references
/// that have no matching definition. CommonMark renders them as plain text.
pub(super) fn extract_unresolved_references(source: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let callback = |link: pulldown_cmark::BrokenLink<'_>| {
        match link.link_type {
            LinkType::Shortcut | LinkType::Collapsed => {
                spans.push(full_link_span(link.span, link.link_type));
            }
            _ => {}
        }
        None
    };
    Parser::new_with_broken_link_callback(source, parser_options(), Some(callback)).for_each(drop);
    spans
}

/// Extract Obsidian and Markdown internal links from one text region into a
/// syntax-neutral view.
pub(super) fn extract_internal_links(region: &TextRegion<'_>) -> Vec<InternalLinkOccurrence> {
    let mut links = OpenLinks::default();
    // Started links and images with what `internal_link` needs at their end.
    let mut started = Vec::new();
    let mut found = Vec::new();
    for (event, range) in Parser::new_ext(region.text, parser_options()).into_offset_iter() {
        let inline_destination = links.observe(region.text, &event, &range);
        match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                id,
                ..
            }) => started.push((range, link_type, dest_url, id, false)),
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                id,
                ..
            }) => {
                let link_type = match link_type {
                    LinkType::WikiLink { .. } => LinkType::WikiLink {
                        has_pothole: !id.is_empty(),
                    },
                    other => other,
                };
                started.push((range, link_type, dest_url, id, true));
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                let (range, link_type, dest_url, id, embed) = started
                    .pop()
                    .expect("pulldown-cmark ends each link and image it starts");
                let start = range.start;
                found.extend(
                    internal_link(
                        region,
                        range,
                        link_type,
                        &dest_url,
                        &id,
                        embed,
                        inline_destination,
                    )
                    .map(|link| (start, link)),
                );
            }
            _ => {}
        }
    }
    // An image inside a link's text ends first.
    found.sort_by_key(|(start, _)| *start);
    found.into_iter().map(|(_, link)| link).collect()
}

/// pulldown-cmark's range for a collapsed reference `[text][]` stops before
/// the empty `[]` label; extend it to cover the whole link.
fn full_link_span(range: Range<usize>, link_type: LinkType) -> Range<usize> {
    match link_type {
        LinkType::Collapsed | LinkType::CollapsedUnknown => range.start..range.end + "[]".len(),
        _ => range,
    }
}

fn internal_link(
    region: &TextRegion<'_>,
    range: Range<usize>,
    link_type: LinkType,
    destination: &str,
    reference_id: &str,
    embed: bool,
    inline_destination: Option<Range<usize>>,
) -> Option<InternalLinkOccurrence> {
    let range = full_link_span(range, link_type);
    let markup = &region.text[range.clone()];
    let (style, target, fragment) = match link_type {
        LinkType::WikiLink { .. } => {
            let (page, fragment) = split_fragment(destination);
            (
                LinkStyle::Obsidian,
                InternalLinkTarget::PageName(PageId::from(page)),
                fragment,
            )
        }
        LinkType::Inline | LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut => {
            let (path, fragment) = split_fragment(destination);
            if !path.is_empty() && !markdown_links::is_relative_md_path(path) {
                return None;
            }
            (
                LinkStyle::Markdown,
                InternalLinkTarget::Path(path.to_owned()),
                fragment,
            )
        }
        _ => return None,
    };

    let destination_range = match link_type {
        LinkType::WikiLink { .. } => wikilink_destination_range(markup, destination)
            .map(|inner| range.start + inner.start..range.start + inner.end),
        LinkType::Inline => inline_destination,
        _ => None,
    };
    Some(InternalLinkOccurrence {
        style,
        target,
        fragment,
        display_text: link_text(markup, style),
        destination: destination_range.map(|destination| region.span(destination)),
        span: region.span(range),
        reference_label: matches!(
            link_type,
            LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut
        )
        .then(|| reference_id.to_owned()),
        embed,
    })
}

fn split_fragment(destination: &str) -> (&str, Option<LinkFragment>) {
    let (page, fragment) =
        destination
            .split_once('#')
            .map_or((destination, None), |(page, fragment)| {
                let fragment = fragment
                    .strip_prefix('^')
                    .map(|block| LinkFragment::Block(BlockId::from(block)))
                    .unwrap_or_else(|| LinkFragment::Heading(fragment.to_owned()));
                (page, Some(fragment))
            });
    (page, fragment)
}

fn link_text(markup: &str, style: LinkStyle) -> String {
    if style == LinkStyle::Obsidian {
        let inner = markup
            .trim_start_matches('!')
            .strip_prefix("[[")
            .and_then(|text| text.strip_suffix("]]"))
            .unwrap_or(markup);
        return inner
            .split_once('|')
            .map_or_else(
                || inner.split('#').next().unwrap_or(inner),
                |(_, alias)| alias,
            )
            .to_owned();
    }

    let Some(start) = markup.find('[') else {
        return markup.to_owned();
    };
    let mut escaped = false;
    let mut depth = 0;
    for (offset, ch) in markup[start + 1..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' if depth == 0 => return markup[start + 1..start + 1 + offset].to_owned(),
            ']' => depth -= 1,
            _ => {}
        }
    }
    markup.to_owned()
}

/// Labels used by reference links and images, one entry per use.
pub(super) fn extract_reference_uses(source: &str) -> Vec<String> {
    Parser::new_ext(source, parser_options())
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

pub(super) fn extract_reference_definitions(source: &str) -> Vec<MarkdownReferenceDefinition> {
    let parser = Parser::new_ext(source, parser_options());
    let mut definitions = parser
        .reference_definitions()
        .iter()
        .map(|(label, definition)| MarkdownReferenceDefinition {
            label: label.to_owned(),
            destination: definition.dest.to_string(),
            destination_range: reference_definition_destination_range(
                source,
                definition.span.clone(),
            ),
            byte_range: definition.span.clone(),
        })
        .collect::<Vec<_>>();
    definitions.sort_by_key(|definition| definition.byte_range.start);
    definitions
}

/// The range of `destination` right after the opening `[[` of an Obsidian link.
fn wikilink_destination_range(markup: &str, destination: &str) -> Option<Range<usize>> {
    let start = markup.find("[[")? + 2;
    markup[start..]
        .starts_with(destination)
        .then_some(start..start + destination.len())
}

/// The destination of an inline link or image whose text ends at `text_end`,
/// right after the text's closing `](`.
fn inline_destination_range(source: &str, text_end: usize, dest_url: &str) -> Option<Range<usize>> {
    source.get(text_end..)?.starts_with("](").then_some(())?;
    destination_at(source, text_end + 2, dest_url)
}

/// The destination written at `start` of `markup`, right after `](`.
fn destination_at(markup: &str, mut start: usize, dest_url: &str) -> Option<Range<usize>> {
    while markup
        .as_bytes()
        .get(start)
        .is_some_and(u8::is_ascii_whitespace)
    {
        start += 1;
    }
    if markup.as_bytes().get(start) == Some(&b'<') {
        let inner_start = start + 1;
        let inner_end = find_unescaped(&markup[inner_start..], '>')? + inner_start;
        return (&markup[inner_start..inner_end] == dest_url).then_some(inner_start..inner_end);
    }
    let mut escaped = false;
    let mut parentheses = 0;
    let mut end = start;
    for (offset, character) in markup[start..].char_indices() {
        if escaped {
            escaped = false;
            end = start + offset + character.len_utf8();
            continue;
        }
        match character {
            '\\' => escaped = true,
            '(' => parentheses += 1,
            ')' if parentheses == 0 => break,
            ')' => parentheses -= 1,
            character if character.is_whitespace() && parentheses == 0 => break,
            _ => {}
        }
        end = start + offset + character.len_utf8();
    }
    (end > start).then_some(start..end)
}

fn reference_definition_destination_range(
    source: &str,
    span: Range<usize>,
) -> Option<Range<usize>> {
    let definition = &source[span.clone()];
    let label_start = definition.find('[')? + 1;
    let mut escaped = false;
    let label_end = definition[label_start..]
        .char_indices()
        .find_map(|(offset, character)| {
            if escaped {
                escaped = false;
                return None;
            }
            if character == '\\' {
                escaped = true;
                return None;
            }
            (character == ']' && definition.as_bytes().get(label_start + offset + 1) == Some(&b':'))
                .then_some(label_start + offset)
        })?;
    let mut start = label_end + 2;
    while definition
        .as_bytes()
        .get(start)
        .is_some_and(u8::is_ascii_whitespace)
    {
        start += 1;
    }
    if definition.as_bytes().get(start) == Some(&b'<') {
        let inner_start = start + 1;
        let inner_end = find_unescaped(&definition[inner_start..], '>')? + inner_start;
        return Some(span.start + inner_start..span.start + inner_end);
    }

    let mut escaped = false;
    let mut parentheses = 0;
    let mut end = start;
    for (offset, character) in definition[start..].char_indices() {
        if escaped {
            escaped = false;
            end = start + offset + character.len_utf8();
            continue;
        }
        match character {
            '\\' => escaped = true,
            '(' => parentheses += 1,
            ')' if parentheses > 0 => parentheses -= 1,
            character if character.is_whitespace() && parentheses == 0 => break,
            _ => {}
        }
        end = start + offset + character.len_utf8();
    }
    (end > start).then_some(span.start + start..span.start + end)
}

fn find_unescaped(source: &str, needle: char) -> Option<usize> {
    let mut escaped = false;
    source.char_indices().find_map(|(offset, character)| {
        if escaped {
            escaped = false;
            return None;
        }
        if character == '\\' {
            escaped = true;
            return None;
        }
        (character == needle).then_some(offset)
    })
}

/// Extract all headings from the source.
pub(super) fn extract_headings(source: &str) -> Vec<Heading> {
    let parser = Parser::new_ext(source, parser_options());
    let offset_iter = parser.into_offset_iter();
    let mut headings = Vec::new();
    let mut in_heading: Option<(u8, Range<usize>)> = None;
    let mut heading_text = String::new();

    for (event, range) in offset_iter {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading = Some((level as u8, range));
                heading_text.clear();
            }
            Event::Text(text) | Event::Code(text) if in_heading.is_some() => {
                heading_text.push_str(&text);
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, start_range)) = in_heading.take() {
                    headings.push(Heading {
                        level,
                        text: std::mem::take(&mut heading_text),
                        byte_range: start_range.start..range.end,
                    });
                }
            }
            _ => {}
        }
    }

    headings
}

/// Extract block IDs (lines like `^block-id`) from the source.
pub(super) fn extract_block_ids(source: &str) -> Vec<BlockId> {
    // Block IDs appear as `^identifier` at the end of a line, typically after content
    // or on their own line. We scan the raw source since pulldown-cmark treats these
    // as regular text.
    let mut block_ids = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(id) = trimmed.strip_prefix('^')
            && !id.is_empty()
            && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            block_ids.push(BlockId::from(id));
        }
        // Also check for block IDs at end of a line: "content ^block-id"
        if let Some(pos) = trimmed.rfind(" ^") {
            let candidate = &trimmed[pos + 2..];
            if !candidate.is_empty()
                && candidate
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                block_ids.push(BlockId::from(candidate));
            }
        }
    }
    block_ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_span::TextSpan;

    /// Each run as `(kind, text, source text it covers)`.
    fn runs(source: &str) -> Vec<(RegionKind, String, String)> {
        extract_text_runs(source)
            .into_iter()
            .map(|run| {
                let covered = source[run.source_range(0..run.text().len())].to_owned();
                (run.kind, run.text().to_owned(), covered)
            })
            .collect()
    }

    fn run(kind: RegionKind, text: &str, covered: &str) -> (RegionKind, String, String) {
        (kind, text.to_owned(), covered.to_owned())
    }

    #[test]
    fn prose_joins_across_soft_breaks_in_any_container() {
        assert_eq!(
            runs("Named\nenvironment here.\n\n> quoted\n> line\n\n- item\n  continued\n"),
            [
                run(
                    RegionKind::Prose,
                    "Named environment here.",
                    "Named\nenvironment here."
                ),
                run(RegionKind::Prose, "quoted line", "quoted\n> line"),
                run(RegionKind::Prose, "item continued", "item\n  continued"),
            ]
        );
    }

    #[test]
    fn emphasis_links_code_and_hard_breaks_end_prose_runs() {
        use RegionKind::*;
        assert_eq!(
            runs("a *b* [c](x.md) [[D|d]] `e` f  \ng\n"),
            [
                run(Prose, "a ", "a "),
                run(Prose, "b", "b"),
                run(Prose, " ", " "),
                run(LinkText, "c", "c"),
                run(LinkDestination, "x.md", "x.md"),
                run(Prose, " ", " "),
                run(LinkDestination, "D", "D"),
                run(LinkText, "d", "d"),
                run(Prose, " ", " "),
                run(InlineCode, "e", "e"),
                run(Prose, " f", " f"),
                run(Prose, "g", "g"),
            ]
        );
    }

    #[test]
    fn link_destinations_cover_every_link_form() {
        let destinations = runs(
            "[a](https://x.org/a) <https://x.org/b> [[Page#Head|c]] ![[Embed]] [d][r] ![e](f.png)\n\n[r]: https://x.org/r\n",
        )
        .into_iter()
        .filter(|(kind, ..)| *kind == RegionKind::LinkDestination)
        .map(|(_, text, _)| text)
        .collect::<Vec<_>>();
        assert_eq!(
            destinations,
            [
                "https://x.org/a",
                "https://x.org/b",
                "Page#Head",
                "Embed",
                "f.png",
                "https://x.org/r"
            ]
        );
    }

    #[test]
    fn link_destinations_skip_links_inside_link_text() {
        use RegionKind::*;
        let kinds = runs("[![badge](b.png)](https://x.org) [`](`](y.md) [[Plain]]\n")
            .into_iter()
            .filter(|(kind, ..)| matches!(kind, LinkText | LinkDestination))
            .map(|(kind, text, _)| (kind, text))
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                (LinkDestination, "b.png".to_owned()),
                (LinkDestination, "https://x.org".to_owned()),
                (LinkDestination, "y.md".to_owned()),
                (LinkDestination, "Plain".to_owned()),
            ]
        );
    }

    #[test]
    fn inline_destinations_follow_the_end_of_the_link_text() {
        let destinations = runs("[a](x\\_y.md \"](z)\")\n")
            .into_iter()
            .filter(|(kind, ..)| *kind == RegionKind::LinkDestination)
            .map(|(_, _, covered)| covered)
            .collect::<Vec<_>>();
        assert_eq!(destinations, ["x\\_y.md"]);
    }

    #[test]
    fn code_spans_read_line_endings_as_spaces_and_strip_padding() {
        let spans = |source: &str| {
            runs(source)
                .into_iter()
                .filter(|(kind, ..)| *kind == RegionKind::InlineCode)
                .map(|(_, text, covered)| (text, covered))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            spans("`` `x` `` and > `foo\nbar`\n"),
            [
                ("`x`".to_owned(), "`x`".to_owned()),
                ("foo bar".to_owned(), "foo\nbar".to_owned()),
            ]
        );
        // pulldown-cmark reads each of `\r` and `\n` as a space.
        assert_eq!(
            spans("> `foo\r\n> bar`\r\n"),
            [("foo  bar".to_owned(), "foo\r\n> bar".to_owned())]
        );
    }

    #[test]
    fn code_blocks_are_one_run_whatever_their_fence() {
        use RegionKind::*;
        let source = "~~~\nx = 1\ny = 2\n~~~\n\n    indented\n    code\n\n- item\n\n  ```\n  listed\n  ```\n";
        let code = runs(source)
            .into_iter()
            .filter(|(kind, ..)| *kind == CodeBlock)
            .map(|(_, text, _)| text)
            .collect::<Vec<_>>();
        assert_eq!(code, ["x = 1\ny = 2\n", "indented\ncode\n", "listed\n"]);
    }

    #[test]
    fn classifies_headings_frontmatter_html_and_skips_image_alt() {
        use RegionKind::*;
        let kinds =
            runs("---\ntitle: T\n---\n# Head\n\n<div>\nblock\n</div>\n\n![alt](i.png) <b>x</b>\n")
                .into_iter()
                .map(|(kind, text, _)| (kind, text))
                .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                (Frontmatter, "title: T\n".to_owned()),
                (Heading, "Head".to_owned()),
                (Html, "<div>\nblock\n</div>\n".to_owned()),
                (LinkDestination, "i.png".to_owned()),
                (Prose, " ".to_owned()),
                (Html, "<b>".to_owned()),
                (Prose, "x".to_owned()),
                (Html, "</b>".to_owned()),
            ]
        );
    }

    fn body_links(source: &str) -> Vec<InternalLinkOccurrence> {
        extract_internal_links(&TextRegion::body(source))
    }

    #[test]
    fn extracts_wikilinks_with_fragments() {
        let source = "See [[post-training#^method-comparison]] for details.";
        let wikilinks = body_links(source);
        assert_eq!(wikilinks.len(), 1);
        assert_eq!(
            wikilinks[0].target,
            InternalLinkTarget::PageName(PageId::from("post-training"))
        );
        assert_eq!(
            wikilinks[0].fragment,
            Some(LinkFragment::Block(BlockId::from("method-comparison")))
        );
    }

    #[test]
    fn extracts_embed_wikilinks() {
        let source = "![[post-training#^method-comparison]]";
        let wikilinks = body_links(source);
        assert_eq!(wikilinks.len(), 1);
        assert_eq!(
            wikilinks[0].target,
            InternalLinkTarget::PageName(PageId::from("post-training"))
        );
    }

    #[test]
    fn extracts_heading_fragment() {
        let source = "See [[page#Some Heading]] for details.";
        let wikilinks = body_links(source);
        assert_eq!(wikilinks.len(), 1);
        assert_eq!(
            wikilinks[0].fragment,
            Some(LinkFragment::Heading("Some Heading".to_owned()))
        );
    }

    #[test]
    fn extracts_both_internal_link_styles() {
        let source = "See [[Page#Heading|wiki]], [inline](topics/Page.md#heading), [full][Page#Heading], and [Page].\n\n[Page#Heading]: topics/Page.md#heading\n[Page]: topics/Page.md\n";
        let links = body_links(source);

        assert_eq!(links.len(), 4);
        assert_eq!(links[0].style, LinkStyle::Obsidian);
        assert_eq!(
            links[0].target,
            InternalLinkTarget::PageName(PageId::from("Page"))
        );
        assert_eq!(
            links[0].fragment,
            Some(LinkFragment::Heading("Heading".to_owned()))
        );
        assert_eq!(links[0].display_text, "wiki");
        assert_eq!(links[1].style, LinkStyle::Markdown);
        assert_eq!(
            links[1].target,
            InternalLinkTarget::Path("topics/Page.md".to_owned())
        );
        assert_eq!(
            links[1].fragment,
            Some(LinkFragment::Heading("heading".to_owned()))
        );
        assert_eq!(links[1].display_text, "inline");
        assert_eq!(links[2].reference_label.as_deref(), Some("Page#Heading"));
        assert_eq!(links[3].reference_label.as_deref(), Some("Page"));
    }

    #[test]
    fn excludes_external_markdown_documents_from_internal_links() {
        let source = "See [remote](https://example.com/readme.md), [file](file:readme.md), [ftp](ftp:readme.md), [encoded](topics/readme%2Emd), and [local](topics/readme.md).";
        let links = body_links(source);

        assert_eq!(links.len(), 2);
        assert_eq!(
            links[0].target,
            InternalLinkTarget::Path("topics/readme%2Emd".to_owned())
        );
        assert_eq!(
            links[1].target,
            InternalLinkTarget::Path("topics/readme.md".to_owned())
        );
    }

    #[test]
    fn extracts_headings() {
        let source = "# Title\n\nParagraph\n\n## Section One\n\nMore text\n\n### Use `inline code`";
        let headings = extract_headings(source);
        assert_eq!(headings.len(), 3);
        assert_eq!(headings[0].level, 1);
        assert_eq!(headings[0].text, "Title");
        assert_eq!(headings[1].level, 2);
        assert_eq!(headings[1].text, "Section One");
        assert_eq!(headings[2].level, 3);
        assert_eq!(headings[2].text, "Use inline code");
    }

    #[test]
    fn extracts_block_ids() {
        let source = "Some content\n\n^method-comparison\n\nMore content ^inline-block";
        let block_ids = extract_block_ids(source);
        assert_eq!(block_ids.len(), 2);
        assert_eq!(block_ids[0].as_str(), "method-comparison");
        assert_eq!(block_ids[1].as_str(), "inline-block");
    }

    #[test]
    fn unresolved_references_cover_their_brackets() {
        let source = "A [shortcut] and [collapsed][] and [defined] and [full][missing].\n\n[defined]: x.md\n";
        let spans = extract_unresolved_references(source)
            .into_iter()
            .map(|span| &source[span])
            .collect::<Vec<_>>();
        assert_eq!(spans, ["[shortcut]", "[collapsed][]"]);
    }

    #[test]
    fn collapsed_link_range_includes_empty_label() {
        let source = "See [Page][] now.\n\n[Page]: Page.md\n";
        let links = body_links(source);
        assert_eq!(links[0].span, TextSpan::Source(4..12));
        assert_eq!(links[0].display_text, "Page");
    }

    fn destinations(source: &str) -> Vec<&str> {
        let document = crate::markdown_document::MarkdownDocument::new(source.to_owned());
        let mut texts = body_links(source)
            .into_iter()
            .filter_map(|link| link.destination)
            .map(|span| match span {
                TextSpan::Source(range) => range,
                TextSpan::Value { .. } => unreachable!("body link"),
            })
            .chain(
                document
                    .reference_definitions()
                    .iter()
                    .filter_map(|definition| definition.destination_range.clone()),
            )
            .collect::<Vec<_>>();
        texts.sort_by_key(|range| range.start);
        texts.into_iter().map(|range| &source[range]).collect()
    }

    #[test]
    fn destination_spans_cover_only_the_written_destination() {
        assert_eq!(
            destinations("See [[Page#Heading|alias]] and ![[Embed]].\n"),
            ["Page#Heading", "Embed"]
        );
        assert_eq!(
            destinations("See [topic](topics/old.md \"topics/old.md\").\n"),
            ["topics/old.md"]
        );
        assert_eq!(
            destinations("See [topic](topics/Old(Name).md).\n"),
            ["topics/Old(Name).md"]
        );
        assert_eq!(
            destinations("See [t](<topics/Old Name.md#h>).\n"),
            ["topics/Old Name.md#h"]
        );
        assert_eq!(
            destinations("See [topic][topic].\n\n[topic]: topics/old.md \"title\"\n"),
            ["topics/old.md"]
        );
        assert_eq!(
            destinations("See [topic].\n\n[topic]:\n  topics/Old%20Name.md \"title\"\n"),
            ["topics/Old%20Name.md"]
        );
        assert_eq!(
            destinations("[foo\\]:bar]: topics/Old%20Name.md\n"),
            ["topics/Old%20Name.md"]
        );
    }
}
