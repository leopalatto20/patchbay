use std::collections::BTreeMap;

use serde_yaml_ng::Value;

use crate::error::FrontmatterError;

/// Result of splitting a Markdown document into optional YAML frontmatter and verbatim body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitFrontmatter<'a> {
    pub yaml: Option<&'a str>,
    pub body: &'a str,
}

/// Splits leading YAML frontmatter (`---` ... `---` or `...`) from a Markdown document.
///
/// - Strips a leading UTF-8 BOM (`\u{feff}`) if present.
/// - Tolerates LF and CRLF line endings.
/// - Returns `FrontmatterError::UnclosedFrontmatter` if line 1 is `---` with no closing delimiter.
/// - Preserves `body` byte-for-byte after the closing delimiter line.
pub fn split_frontmatter(input: &str) -> Result<SplitFrontmatter<'_>, FrontmatterError> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);

    let (first_line, first_line_end) = next_line(text, 0);
    if strip_line_ending(first_line) != "---" {
        return Ok(SplitFrontmatter {
            yaml: None,
            body: text,
        });
    }

    let yaml_start = first_line_end;
    let mut cursor = yaml_start;
    while cursor < text.len() {
        let (line, next_cursor) = next_line(text, cursor);
        let trimmed = strip_line_ending(line);
        if trimmed == "---" || trimmed == "..." {
            return Ok(SplitFrontmatter {
                yaml: Some(&text[yaml_start..cursor]),
                body: &text[next_cursor..],
            });
        }
        cursor = next_cursor;
    }

    Err(FrontmatterError::UnclosedFrontmatter)
}

/// Parses a YAML frontmatter slice into a deterministic string-keyed mapping.
pub fn parse_yaml_mapping(yaml: &str) -> Result<BTreeMap<String, Value>, FrontmatterError> {
    if yaml.trim().is_empty() {
        return Ok(BTreeMap::new());
    }

    let value: Value =
        serde_yaml_ng::from_str(yaml).map_err(|err| FrontmatterError::Yaml(err.to_string()))?;

    match value {
        Value::Null => Ok(BTreeMap::new()),
        Value::Mapping(mapping) => {
            let mut out = BTreeMap::new();
            for (k, v) in mapping {
                let Some(key) = k.as_str() else {
                    return Err(FrontmatterError::Yaml(
                        "frontmatter keys must be strings".to_owned(),
                    ));
                };
                out.insert(key.to_owned(), v);
            }
            Ok(out)
        }
        _ => Err(FrontmatterError::NotAMapping),
    }
}

fn next_line(text: &str, start: usize) -> (&str, usize) {
    match text[start..].find('\n') {
        Some(rel_idx) => {
            let end = start + rel_idx + 1;
            (&text[start..end], end)
        }
        None => (&text[start..], text.len()),
    }
}

fn strip_line_ending(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// Removes and validates a required non-empty string field from a YAML frontmatter mapping.
pub(crate) fn extract_required_string(
    map: &mut BTreeMap<String, Value>,
    field: &'static str,
) -> Result<String, FrontmatterError> {
    extract_optional_string(map, field)?.ok_or(FrontmatterError::MissingField(field))
}

/// Removes and validates an optional non-empty string field from a YAML frontmatter mapping.
pub(crate) fn extract_optional_string(
    map: &mut BTreeMap<String, Value>,
    field: &'static str,
) -> Result<Option<String>, FrontmatterError> {
    match map.remove(field) {
        None => Ok(None),
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                return Err(FrontmatterError::EmptyField(field));
            }
            Ok(Some(s))
        }
        Some(_) => Err(FrontmatterError::InvalidFieldType {
            field,
            expected: "string",
        }),
    }
}
