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

/// A string value in frontmatter: where its YAML scalar sits in the source,
/// the top-level field it belongs to, and its decoded text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrontmatterValue {
    /// Source bytes of the whole scalar, including quotes.
    pub scalar: Range<usize>,
    /// Top-level key the value is under, at any depth.
    pub field: String,
    pub text: String,
    single_quoted: bool,
    /// Block scalars end with the line break before the next key.
    ends_line: bool,
}

impl FrontmatterValue {
    /// YAML source for a scalar holding `text`, to replace this value's scalar.
    /// A single-quoted value stays single-quoted when `text` allows it; anything
    /// else becomes double-quoted, which can hold any text in any context.
    pub(crate) fn encode(&self, text: &str) -> String {
        let mut encoded = if self.single_quoted && !text.chars().any(needs_escape) {
            format!("'{}'", text.replace('\'', "''"))
        } else {
            let mut quoted = String::from('"');
            for character in text.chars() {
                match character {
                    '"' => quoted.push_str("\\\""),
                    '\\' => quoted.push_str("\\\\"),
                    '\n' => quoted.push_str("\\n"),
                    '\t' => quoted.push_str("\\t"),
                    '\r' => quoted.push_str("\\r"),
                    character if needs_escape(character) => {
                        quoted.push_str(&format!("\\u{:04X}", u32::from(character)));
                    }
                    character => quoted.push(character),
                }
            }
            quoted.push('"');
            quoted
        };
        if self.ends_line {
            encoded.push('\n');
        }
        encoded
    }
}

/// Characters a YAML quoted scalar cannot hold literally on one line.
fn needs_escape(character: char) -> bool {
    character.is_control() || matches!(character, '\u{2028}' | '\u{2029}' | '\u{FEFF}')
}

/// Every string value under a top-level key of the source's frontmatter, in
/// source order. Empty when there is no frontmatter, it is not a mapping, or it
/// is not valid YAML; `parse_frontmatter` reports the latter.
pub(crate) fn frontmatter_values(source: &str) -> Vec<FrontmatterValue> {
    use saphyr_parser::{Event, Parser, ScalarStyle};

    /// Whether the next scalar in the innermost mapping is a key.
    enum Container {
        Mapping { expects_key: bool },
        Sequence,
    }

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
    let mut stack: Vec<Container> = Vec::new();
    let mut field: Option<String> = None;
    let mut values = Vec::new();
    for event in Parser::new_from_str(yaml) {
        let Ok((event, span)) = event else {
            return Vec::new();
        };
        // A value just ended if the enclosing mapping was expecting one.
        let finish_value = |stack: &mut Vec<Container>| {
            if let Some(Container::Mapping { expects_key }) = stack.last_mut() {
                *expects_key = !*expects_key;
            }
        };
        match event {
            Event::MappingStart(..) => stack.push(Container::Mapping { expects_key: true }),
            Event::SequenceStart(..) => stack.push(Container::Sequence),
            Event::MappingEnd | Event::SequenceEnd => {
                stack.pop();
                finish_value(&mut stack);
            }
            Event::Scalar(text, style, ..) => {
                let is_key = matches!(stack.last(), Some(Container::Mapping { expects_key: true }));
                if is_key && stack.len() == 1 {
                    field = Some(text.to_string());
                } else if !is_key && let Some(field) = &field {
                    let scalar = yaml_start + byte_offsets[span.start.index()]
                        ..yaml_start + byte_offsets[span.end.index()];
                    values.push(FrontmatterValue {
                        ends_line: source[scalar.clone()].ends_with('\n'),
                        scalar,
                        field: field.clone(),
                        text: text.into_owned(),
                        single_quoted: style == ScalarStyle::SingleQuoted,
                    });
                }
                finish_value(&mut stack);
            }
            Event::Alias(_) => finish_value(&mut stack),
            _ => {}
        }
    }
    values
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
    fn frontmatter_values_cover_whole_scalars() {
        let source = "---\ntitle: Bob's page\nrefines: \"[[JOB-2]]\"\narea: ['[x](../x.md)', \"é\n  [[Y]]\"]\nnested: {inner: [deep]}\nnote: |\n  [[Z]]\n# c: \"[[W]]\"\n---\nBody\n";
        let values = frontmatter_values(source)
            .into_iter()
            .map(|value| (&source[value.scalar], value.field, value.text))
            .collect::<Vec<_>>();
        let expected = [
            ("Bob's page", "title", "Bob's page"),
            ("\"[[JOB-2]]\"", "refines", "[[JOB-2]]"),
            ("'[x](../x.md)'", "area", "[x](../x.md)"),
            ("\"é\n  [[Y]]\"", "area", "é [[Y]]"),
            ("deep", "nested", "deep"),
            ("|\n  [[Z]]\n", "note", "[[Z]]\n"),
        ]
        .map(|(scalar, field, text)| (scalar, field.to_owned(), text.to_owned()));
        assert_eq!(values, expected);
    }

    #[test]
    fn encoded_values_decode_to_their_text() {
        let texts = [
            "plain [[X]]",
            "Bob's [[page]]",
            r#"say "hi" \ back"#,
            "two\nlines\twith tab",
            "bell\u{7} and \u{2028} separator",
            "é ü 漢字",
        ];
        for original in ["'x'", "\"x\"", "|\n  x\n"] {
            let source = format!(
                "---\nkey: {original}{}next: 1\n---\n",
                if original.ends_with('\n') { "" } else { "\n" }
            );
            let value = frontmatter_values(&source).remove(0);
            for text in texts {
                let encoded = value.encode(text);
                let edited = format!(
                    "{}{encoded}{}",
                    &source[..value.scalar.start],
                    &source[value.scalar.end..]
                );
                assert_eq!(frontmatter_values(&edited)[0].text, text, "{encoded}");
            }
        }
    }
}
