use std::ops::Range;

use once_cell::unsync::OnceCell;

use crate::error::FrontmatterError;
use crate::frontmatter::{self, Frontmatter, FrontmatterValue};
use crate::page::{BlockId, Heading, InternalLinkOccurrence, LinkStyle, github_heading_anchors};
use crate::splice::{self, EditRangeError, SourceEdits};
use crate::text_span::{Edits, TextSpan};

mod parse;

/// Text links are parsed from: the body, or one decoded frontmatter value.
pub(crate) struct TextRegion<'a> {
    text: &'a str,
    /// Index of the frontmatter value, or `None` for the body.
    value: Option<usize>,
}

impl<'a> TextRegion<'a> {
    pub(crate) fn body(source: &'a str) -> Self {
        Self {
            text: source,
            value: None,
        }
    }

    /// Span of `range` in this region's text.
    fn span(&self, range: Range<usize>) -> TextSpan {
        match self.value {
            None => TextSpan::Source(range),
            Some(value) => TextSpan::Value {
                value,
                within: range,
            },
        }
    }
}

/// A 1-based line and 1-based byte column in a Markdown file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub line: usize,
    pub col: usize,
}

/// The kind of a region of a Markdown file. Rule configuration names these
/// in kebab case, such as `inline-code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegionKind {
    /// Paragraph, list, table and blockquote text outside links and code.
    Prose,
    Heading,
    /// The content of a code span, without its backticks.
    InlineCode,
    /// A fenced or indented code block's content.
    CodeBlock,
    /// An HTML block or inline HTML tag.
    Html,
    /// The text of a link, including an Obsidian link's display text.
    LinkText,
    /// Where a link or image points: an inline destination, an Obsidian
    /// link target, an autolink, or a reference definition's destination.
    LinkDestination,
    Frontmatter,
}

/// Text of one kind, read as one piece: inline text of a block is joined
/// across soft line breaks, which read as one space; a code block or HTML
/// block is one run. Emphasis, links, code spans and hard breaks end a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRun {
    pub kind: RegionKind,
    text: String,
    pieces: Vec<RunPiece>,
}

/// A source range copied verbatim into a run's text at `text_start`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunPiece {
    text_start: usize,
    source: Range<usize>,
}

impl TextRun {
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Source range of a range of the run's text. A range that spans a soft
    /// break also covers the line break and any indentation or `>` markers.
    pub fn source_range(&self, range: Range<usize>) -> Range<usize> {
        let start_piece = self
            .pieces
            .iter()
            .rfind(|piece| piece.text_start <= range.start)
            .expect("a run's first piece starts at 0");
        let start = match range.start - start_piece.text_start {
            offset if offset < start_piece.source.len() => start_piece.source.start + offset,
            // In a separator: the next piece starts the range.
            _ => self
                .pieces
                .iter()
                .find(|piece| piece.text_start > range.start)
                .map_or(start_piece.source.end, |piece| piece.source.start),
        };
        let end_piece = self
            .pieces
            .iter()
            .rfind(|piece| piece.text_start < range.end)
            .unwrap_or(start_piece);
        let end =
            end_piece.source.start + (range.end - end_piece.text_start).min(end_piece.source.len());
        start..end.max(start)
    }

    fn new(kind: RegionKind, source_text: &str, source: Range<usize>) -> Self {
        Self {
            kind,
            text: source_text.to_owned(),
            pieces: vec![RunPiece {
                text_start: 0,
                source,
            }],
        }
    }

    /// Append `source_text`, found at `source`, after `separator`. A piece
    /// that continues the last one directly extends it.
    fn push(&mut self, separator: &str, source_text: &str, source: Range<usize>) {
        let last = self.pieces.last_mut().expect("a run has a piece");
        if separator.is_empty() && last.source.end == source.start {
            last.source.end = source.end;
        } else {
            self.text.push_str(separator);
            self.pieces.push(RunPiece {
                text_start: self.text.len(),
                source: source.clone(),
            });
        }
        self.text.push_str(source_text);
    }
}

/// A CommonMark link reference definition and its complete source range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownReferenceDefinition {
    pub label: String,
    pub destination: String,
    /// Source range of the destination as written, without `<>`.
    pub destination_range: Option<Range<usize>>,
    pub byte_range: Range<usize>,
}

/// Markdown source plus cached wiki-relevant parsed structure.
pub struct MarkdownDocument {
    source: String,
    frontmatter: OnceCell<Option<Frontmatter>>,
    headings: OnceCell<Vec<Heading>>,
    frontmatter_values: OnceCell<Vec<FrontmatterValue>>,
    internal_links: OnceCell<Vec<InternalLinkOccurrence>>,
    reference_definitions: OnceCell<Vec<MarkdownReferenceDefinition>>,
    reference_uses: OnceCell<Vec<String>>,
    text_runs: OnceCell<Vec<TextRun>>,
    unresolved_references: OnceCell<Vec<Range<usize>>>,
    block_ids: OnceCell<Vec<BlockId>>,
    line_starts: OnceCell<Vec<usize>>,
}

impl MarkdownDocument {
    pub(crate) fn new(source: String) -> Self {
        Self {
            source,
            frontmatter: OnceCell::new(),
            headings: OnceCell::new(),
            frontmatter_values: OnceCell::new(),
            internal_links: OnceCell::new(),
            reference_definitions: OnceCell::new(),
            reference_uses: OnceCell::new(),
            text_runs: OnceCell::new(),
            unresolved_references: OnceCell::new(),
            block_ids: OnceCell::new(),
            line_starts: OnceCell::new(),
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn frontmatter(&self) -> Result<Option<&Frontmatter>, FrontmatterError> {
        self.frontmatter
            .get_or_try_init(|| frontmatter::parse_frontmatter(&self.source))
            .map(Option::as_ref)
    }

    pub(crate) fn set_frontmatter_field_edit(
        &self,
        field: &str,
        value: &str,
    ) -> Result<(Range<usize>, String), FrontmatterError> {
        frontmatter::set_field_edit(self.frontmatter()?, field, value)
    }

    pub fn headings(&self) -> &[Heading] {
        self.headings
            .get_or_init(|| parse::extract_headings(&self.source))
    }

    pub(crate) fn resolve_heading(&self, fragment: &str, style: LinkStyle) -> Option<&Heading> {
        match style {
            LinkStyle::Obsidian => self
                .headings()
                .iter()
                .find(|heading| heading.text.eq_ignore_ascii_case(fragment)),
            LinkStyle::Markdown => self
                .headings()
                .iter()
                .zip(github_heading_anchors(self.headings()))
                .find(|(_, anchor)| anchor == fragment)
                .map(|(heading, _)| heading),
        }
    }

    pub(crate) fn markdown_anchor(&self, heading: &Heading) -> Option<String> {
        self.headings()
            .iter()
            .zip(github_heading_anchors(self.headings()))
            .find(|(candidate, _)| candidate.byte_range == heading.byte_range)
            .map(|(_, anchor)| anchor)
    }

    /// String values under top-level frontmatter keys; `TextSpan::Value`
    /// indexes into them.
    pub(crate) fn frontmatter_values(&self) -> &[FrontmatterValue] {
        self.frontmatter_values
            .get_or_init(|| frontmatter::frontmatter_values(&self.source))
    }

    /// Texts links are parsed from: the body, then each frontmatter value.
    fn text_regions(&self) -> impl Iterator<Item = TextRegion<'_>> {
        let body = TextRegion::body(&self.source);
        let values = self
            .frontmatter_values()
            .iter()
            .enumerate()
            .map(|(index, value)| TextRegion {
                text: &value.text,
                value: Some(index),
            });
        std::iter::once(body).chain(values)
    }

    /// Internal links in the body and in frontmatter values.
    pub fn internal_links(&self) -> &[InternalLinkOccurrence] {
        self.internal_links.get_or_init(|| {
            self.text_regions()
                .flat_map(|region| parse::extract_internal_links(&region))
                .collect()
        })
    }

    /// Internal links in the values of frontmatter `field`.
    pub(crate) fn field_links(&self, field: &str) -> impl Iterator<Item = &InternalLinkOccurrence> {
        self.internal_links().iter().filter(move |link| {
            matches!(link.span, TextSpan::Value { value, .. }
                if self.frontmatter_values()[value].field == field)
        })
    }

    /// The text `span` covers, decoded when in a frontmatter value.
    pub(crate) fn text(&self, span: &TextSpan) -> &str {
        match span {
            TextSpan::Source(range) => &self.source[range.clone()],
            TextSpan::Value { value, within } => {
                &self.frontmatter_values()[*value].text[within.clone()]
            }
        }
    }

    /// The body character right after `span`; `None` in frontmatter values.
    pub(crate) fn char_after(&self, span: &TextSpan) -> Option<char> {
        match span {
            TextSpan::Source(range) => self.source[range.end..].chars().next(),
            TextSpan::Value { .. } => None,
        }
    }

    /// Line and column of a source byte offset.
    pub(crate) fn location(&self, offset: usize) -> Location {
        let starts = self
            .line_starts
            .get_or_init(|| splice::compute_line_offsets(&self.source));
        let line = splice::offset_to_line(starts, offset);
        Location {
            line: line + 1,
            col: offset - starts[line] + 1,
        }
    }

    /// Source offset where `span` starts, or where its value's scalar starts.
    pub(crate) fn source_offset(&self, span: &TextSpan) -> usize {
        match span {
            TextSpan::Source(range) => range.start,
            TextSpan::Value { value, .. } => self.frontmatter_values()[*value].scalar.start,
        }
    }

    /// Byte edits of the source that make `edits`. Edits to a frontmatter
    /// value are applied to its decoded text, and the value's whole scalar is
    /// written back once.
    pub(crate) fn resolve_edits(&self, edits: Edits) -> Result<SourceEdits, EditRangeError> {
        let mut source_edits = Vec::new();
        let mut value_edits: Vec<(usize, SourceEdits)> = Vec::new();
        for (span, text) in edits {
            match span {
                TextSpan::Source(range) => source_edits.push((range, text)),
                TextSpan::Value { value, within } => {
                    match value_edits
                        .iter_mut()
                        .find(|(existing, _)| *existing == value)
                    {
                        Some((_, edits)) => edits.push((within, text)),
                        None => value_edits.push((value, vec![(within, text)])),
                    }
                }
            }
        }
        for (index, edits) in value_edits {
            let value = &self.frontmatter_values()[index];
            splice::validate(&value.text, &edits)?;
            let text = splice::apply(&value.text, &edits);
            source_edits.push((value.scalar.clone(), value.encode(&text)));
        }
        Ok(source_edits)
    }

    /// The source after `edits`.
    pub(crate) fn apply_edits(&self, edits: Edits) -> Result<String, EditRangeError> {
        let edits = self.resolve_edits(edits)?;
        splice::validate(&self.source, &edits)?;
        Ok(splice::apply(&self.source, &edits))
    }

    pub fn reference_definitions(&self) -> &[MarkdownReferenceDefinition] {
        self.reference_definitions
            .get_or_init(|| parse::extract_reference_definitions(&self.source))
    }

    /// Labels used by reference links and images, one entry per use.
    pub fn reference_uses(&self) -> &[String] {
        self.reference_uses
            .get_or_init(|| parse::extract_reference_uses(&self.source))
    }

    /// Source spans of `[text]` and `[text][]` references with no definition.
    pub fn unresolved_references(&self) -> &[Range<usize>] {
        self.unresolved_references
            .get_or_init(|| parse::extract_unresolved_references(&self.source))
    }

    /// The file's text runs in source order.
    pub fn text_runs(&self) -> &[TextRun] {
        self.text_runs
            .get_or_init(|| parse::extract_text_runs(&self.source))
    }

    pub fn block_ids(&self) -> &[BlockId] {
        self.block_ids
            .get_or_init(|| parse::extract_block_ids(&self.source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locates_offsets_by_line_and_byte_column() {
        let document = MarkdownDocument::new("line one\nline two\nline three".to_owned());
        assert_eq!(document.location(0), Location { line: 1, col: 1 });
        assert_eq!(document.location(6), Location { line: 1, col: 7 });
        assert_eq!(document.location(9), Location { line: 2, col: 1 });
        assert_eq!(document.location(14), Location { line: 2, col: 6 });
        assert_eq!(document.location(18), Location { line: 3, col: 1 });
    }
}
