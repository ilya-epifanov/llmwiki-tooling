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

/// Classification of a byte range within a markdown source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeKind {
    /// Regular text where bare mentions should be detected.
    Prose,
    /// Heading content — bare mentions should not be linked here.
    Heading,
    /// YAML frontmatter block.
    Frontmatter,
    /// Fenced or indented code block.
    CodeBlock,
    /// Inline code span.
    InlineCode,
    /// An existing wikilink `[[...]]`.
    Wikilink,
    /// An embed `![[...]]`.
    Embed,
    /// An autolink or URL.
    Url,
    /// Raw HTML block.
    HtmlBlock,
    /// HTML inline tag.
    HtmlInline,
}

/// A byte range within the source classified by its structural role.
#[derive(Debug, Clone)]
pub struct ClassifiedRange {
    pub kind: RangeKind,
    pub byte_range: Range<usize>,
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
    classified_ranges: OnceCell<Vec<ClassifiedRange>>,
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
            classified_ranges: OnceCell::new(),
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

    pub fn classified_ranges(&self) -> &[ClassifiedRange] {
        self.classified_ranges
            .get_or_init(|| parse::classify_ranges(&self.source))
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
