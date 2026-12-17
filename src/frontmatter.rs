use std::ops::Range;

use crate::error::FrontmatterError;

/// Parsed YAML frontmatter from a markdown file. Schema-free.
#[derive(Debug, Clone)]
pub struct Frontmatter {
    byte_range: Range<usize>,
    data: serde_yml::Value,
}

impl Frontmatter {
    /// Get a frontmatter field by name.
    pub fn get(&self, field: &str) -> Option<&serde_yml::Value> {
        self.data.get(field)
    }

    /// Check if a field exists in the frontmatter.
    pub fn has_field(&self, field: &str) -> bool {
        self.get(field).is_some()
    }

    /// Get a field as a string list (handles both YAML sequences and single strings).
    pub fn get_str_list(&self, field: &str) -> Vec<&str> {
        match self.get(field) {
            Some(serde_yml::Value::Sequence(seq)) => {
                seq.iter().filter_map(|v| v.as_str()).collect()
            }
            Some(serde_yml::Value::String(s)) => vec![s.as_str()],
            _ => Vec::new(),
        }
    }

    /// Get the full parsed data.
    pub fn data(&self) -> &serde_yml::Value {
        &self.data
    }
}

/// Return the edit that sets a frontmatter field, creating the block if needed.
pub(crate) fn set_field_edit(
    frontmatter: Option<&Frontmatter>,
    field: &str,
    value: &str,
) -> Result<(Range<usize>, String), FrontmatterError> {
    let parsed_value =
        serde_yml::from_str(value).unwrap_or(serde_yml::Value::String(value.to_owned()));
    let (range, yaml_value) = match frontmatter {
        Some(fm) => {
            let mut yaml_value = fm.data.clone();
            let serde_yml::Value::Mapping(ref mut map) = yaml_value else {
                return Err(FrontmatterError::NotMapping);
            };
            map.insert(field.to_owned(), parsed_value);
            (fm.byte_range.clone(), yaml_value)
        }
        None => {
            let mut map = serde_yml::Mapping::new();
            map.insert(field.to_owned(), parsed_value);
            (0..0, serde_yml::Value::Mapping(map))
        }
    };

    let mut new_yaml = serde_yml::to_string(&yaml_value).map_err(|e| FrontmatterError::Yaml {
        source: Box::new(e),
        context: field.to_owned(),
    })?;
    if !new_yaml.ends_with('\n') {
        new_yaml.push('\n');
    }
    Ok((
        range,
        match frontmatter {
            Some(_) => format!("---\n{new_yaml}---\n"),
            None => format!("---\n{new_yaml}---\n\n"),
        },
    ))
}

/// How a frontmatter string value is written, which decides how text inserted
/// into it must be escaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScalarQuote {
    /// Plain or block scalar: inserted text is used as written.
    None,
    /// `'...'`: a quote is written `''`.
    Single,
    /// `"..."`: backslash escapes.
    Double,
}

impl ScalarQuote {
    /// Encode Markdown text for insertion inside a scalar of this style.
    pub(crate) fn escape(self, text: &str) -> String {
        match self {
            Self::None => text.to_owned(),
            Self::Single => text.replace('\'', "''"),
            Self::Double => text.replace('\\', "\\\\").replace('"', "\\\""),
        }
    }
}

/// A frontmatter string value: the source byte range of its text, without
/// quotes, its quoting, and its decoded value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScalarSpan {
    pub byte_range: Range<usize>,
    pub quote: ScalarQuote,
    pub value: String,
}

impl ScalarSpan {
    /// Source offset of each byte of `value`, plus one for its end. `None` when
    /// the value does not decode byte by byte from its source text, as with a
    /// quoted value folded over several lines.
    pub(crate) fn source_offsets(&self, source: &str) -> Option<Vec<usize>> {
        let raw = &source[self.byte_range.clone()];
        let base = self.byte_range.start;
        let mut decoded = String::new();
        let mut offsets = Vec::new();
        let mut chars = raw.char_indices().peekable();
        while let Some((offset, character)) = chars.next() {
            let decoded_char = match (self.quote, character) {
                (ScalarQuote::Single, '\'') => {
                    chars.next_if(|&(_, next)| next == '\'')?;
                    '\''
                }
                (ScalarQuote::Double, '\\') => match chars.next()?.1 {
                    escaped @ ('\\' | '"' | '/') => escaped,
                    't' => '\t',
                    _ => return None,
                },
                (_, character) => character,
            };
            offsets.extend(std::iter::repeat_n(base + offset, decoded_char.len_utf8()));
            decoded.push(decoded_char);
        }
        offsets.push(base + raw.len());
        (decoded == self.value).then_some(offsets)
    }
}

/// Every string value in the source's frontmatter, in source order. Empty when
/// there is no frontmatter or it is not valid YAML; `parse_frontmatter` reports
/// the latter.
pub(crate) fn scalar_spans(source: &str) -> Vec<ScalarSpan> {
    use saphyr_parser::{Event, Parser, ScalarStyle};

    let Some((yaml, _)) = split_frontmatter(source) else {
        return Vec::new();
    };
    let yaml_start = yaml.as_ptr() as usize - source.as_ptr() as usize;
    // saphyr marks positions in characters; map them to byte offsets.
    let byte_offsets = yaml
        .char_indices()
        .map(|(offset, _)| offset)
        .chain([yaml.len()])
        .collect::<Vec<_>>();
    let mut spans = Vec::new();
    for event in Parser::new_from_str(yaml) {
        let Ok((Event::Scalar(value, style, _, _), span)) = event else {
            if event.is_err() {
                return Vec::new();
            }
            continue;
        };
        let start = byte_offsets[span.start.index()];
        let end = byte_offsets[span.end.index()];
        let (quote, quote_len) = match style {
            ScalarStyle::SingleQuoted => (ScalarQuote::Single, 1),
            ScalarStyle::DoubleQuoted => (ScalarQuote::Double, 1),
            _ => (ScalarQuote::None, 0),
        };
        spans.push(ScalarSpan {
            byte_range: yaml_start + start + quote_len..yaml_start + end - quote_len,
            quote,
            value: value.into_owned(),
        });
    }
    spans
}

/// Split frontmatter from markdown source. Returns `(yaml_str, yaml_byte_range)` if present.
fn split_frontmatter(source: &str) -> Option<(&str, Range<usize>)> {
    let trimmed = source.strip_prefix("---")?;
    if !trimmed.starts_with('\n') && !trimmed.starts_with("\r\n") {
        return None;
    }
    let after_opener = source.len() - trimmed.len();
    let closing = trimmed.find("\n---")?;
    let yaml_start = after_opener;
    let yaml_end = yaml_start + closing;
    let block_end_offset = closing + "\n---".len();
    let rest = &trimmed[block_end_offset..];
    let block_end = yaml_start
        + block_end_offset
        + if rest.starts_with('\n') {
            1
        } else if rest.starts_with("\r\n") {
            2
        } else {
            0
        };
    Some((&source[yaml_start..yaml_end], 0..block_end))
}

/// Parse frontmatter from a markdown source string.
pub fn parse_frontmatter(source: &str) -> Result<Option<Frontmatter>, FrontmatterError> {
    let Some((yaml_str, byte_range)) = split_frontmatter(source) else {
        return Ok(None);
    };
    let data: serde_yml::Value =
        serde_yml::from_str(yaml_str).map_err(|e| FrontmatterError::Yaml {
            source: Box::new(e),
            context: yaml_str.chars().take(80).collect(),
        })?;
    Ok(Some(Frontmatter { byte_range, data }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::splice;

    #[test]
    fn parses_standard_frontmatter() {
        let source = "---\ntitle: Test Page\ntags: [a, b]\ndate: 2026-01-01\nsources: [raw/papers/test.md]\n---\n\n# Content";
        let fm = parse_frontmatter(source).unwrap().unwrap();
        assert_eq!(fm.get("title").and_then(|v| v.as_str()), Some("Test Page"));
        assert_eq!(fm.get_str_list("tags"), vec!["a", "b"]);
        assert_eq!(fm.get("date").and_then(|v| v.as_str()), Some("2026-01-01"));
        assert_eq!(fm.get_str_list("sources"), vec!["raw/papers/test.md"]);
        assert_eq!(fm.byte_range.start, 0);
        assert!(source[fm.byte_range].ends_with('\n'));
    }

    #[test]
    fn returns_none_without_frontmatter() {
        let source = "# Just a heading\n\nSome content.";
        assert!(parse_frontmatter(source).unwrap().is_none());
    }

    #[test]
    fn handles_empty_optional_fields() {
        let source = "---\ntitle: Minimal\n---\n\nContent";
        let fm = parse_frontmatter(source).unwrap().unwrap();
        assert_eq!(fm.get("title").and_then(|v| v.as_str()), Some("Minimal"));
        assert!(!fm.has_field("tags"));
        assert!(!fm.has_field("date"));
    }

    #[test]
    fn schema_free_arbitrary_fields() {
        let source = "---\ncustom_field: hello\nnested:\n  key: value\n---\n\nContent";
        let fm = parse_frontmatter(source).unwrap().unwrap();
        assert_eq!(
            fm.get("custom_field").and_then(|v| v.as_str()),
            Some("hello")
        );
        assert!(fm.has_field("nested"));
    }

    #[test]
    fn autolink_field_check() {
        let source = "---\ntitle: Test\nautolink: false\n---\n\nContent";
        let fm = parse_frontmatter(source).unwrap().unwrap();
        assert_eq!(fm.get("autolink"), Some(&serde_yml::Value::Bool(false)));
    }

    #[test]
    fn set_field_edit_updates_mapping_frontmatter() {
        let source = "---\ntitle: Test\n---\n\nContent";
        let fm = parse_frontmatter(source).unwrap().unwrap();
        let edit = set_field_edit(Some(&fm), "published", "true").unwrap();

        assert_eq!(
            splice::apply(source, &[edit]),
            "---\ntitle: Test\npublished: true\n---\n\nContent"
        );
    }

    #[test]
    fn set_field_edit_creates_frontmatter() {
        let source = "# Content\n";
        let edit = set_field_edit(None, "owner", "alice").unwrap();

        assert_eq!(
            splice::apply(source, &[edit]),
            "---\nowner: alice\n---\n\n# Content\n"
        );
    }

    #[test]
    fn set_field_edit_rejects_non_mapping_frontmatter() {
        let source = "---\n- item\n---\n\nContent";
        let fm = parse_frontmatter(source).unwrap().unwrap();

        assert!(matches!(
            set_field_edit(Some(&fm), "owner", "alice"),
            Err(FrontmatterError::NotMapping)
        ));
    }

    #[test]
    fn scalar_spans_cover_value_text() {
        let source = "---\ntitle: Bob's page\nrefines: \"[[JOB-2]]\"\narea: ['[x](../x.md)', \"é [[Y]]\"]\n# note: \"[[Z]]\"\n---\nBody\n";
        let spans = scalar_spans(source)
            .into_iter()
            .map(|span| (&source[span.byte_range.clone()], span.quote))
            .collect::<Vec<_>>();
        assert_eq!(
            spans,
            [
                ("title", ScalarQuote::None),
                ("Bob's page", ScalarQuote::None),
                ("refines", ScalarQuote::None),
                ("[[JOB-2]]", ScalarQuote::Double),
                ("area", ScalarQuote::None),
                ("[x](../x.md)", ScalarQuote::Single),
                ("é [[Y]]", ScalarQuote::Double),
            ]
        );
    }

    #[test]
    fn scalar_quote_escapes_inserted_text() {
        assert_eq!(ScalarQuote::Single.escape("Bob's"), "Bob''s");
        assert_eq!(ScalarQuote::Double.escape(r#"a"b\c"#), r#"a\"b\\c"#);
        assert_eq!(ScalarQuote::None.escape("a'b"), "a'b");
    }

    #[test]
    fn source_offsets_map_decoded_value_to_source() {
        let source = "---\na: 'Bob''s [[X]]'\nb: \"q\\\"[[Y]]\"\nc: \"one\n  two\"\n---\n";
        let spans = scalar_spans(source);
        let single = &spans[1];
        assert_eq!(single.value, "Bob's [[X]]");
        let offsets = single.source_offsets(source).unwrap();
        let link = single.value.find("[[").unwrap();
        assert_eq!(&source[offsets[link]..offsets[single.value.len()]], "[[X]]");
        assert_eq!(&source[offsets[3]..offsets[5]], "''s");

        let double = &spans[3];
        assert_eq!(double.value, "q\"[[Y]]");
        let offsets = double.source_offsets(source).unwrap();
        assert_eq!(&source[offsets[1]..offsets[2]], "\\\"");

        assert_eq!(spans[5].source_offsets(source), None, "folded value");
    }
}
