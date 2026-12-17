use std::ops::Range;

/// A replaceable stretch of a document's text.
///
/// Frontmatter values are addressed in their decoded form, because YAML
/// escaping and line folding make positions inside a value's source text
/// unreliable. Spans are relative to the document that produced them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextSpan {
    /// Bytes of the source file.
    Source(Range<usize>),
    /// Bytes `within` the decoded text of the document's frontmatter value
    /// number `value`.
    Value { value: usize, within: Range<usize> },
}

impl From<Range<usize>> for TextSpan {
    fn from(range: Range<usize>) -> Self {
        Self::Source(range)
    }
}

impl TextSpan {
    /// The part of this span at `relative`, an offset range into its text.
    pub fn sub(&self, relative: Range<usize>) -> Self {
        let narrow = |range: &Range<usize>| {
            debug_assert!(range.start + relative.end <= range.end);
            range.start + relative.start..range.start + relative.end
        };
        match self {
            Self::Source(range) => Self::Source(narrow(range)),
            Self::Value { value, within } => Self::Value {
                value: *value,
                within: narrow(within),
            },
        }
    }

    /// Length of the spanned text in bytes.
    pub fn len(&self) -> usize {
        match self {
            Self::Source(range) | Self::Value { within: range, .. } => range.len(),
        }
    }
}

/// Replacements addressed by `TextSpan`, as scans over a document produce them.
pub type Edits = Vec<(TextSpan, String)>;
