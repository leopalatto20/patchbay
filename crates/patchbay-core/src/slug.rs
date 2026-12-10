use std::borrow::Borrow;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};

/// Maximum length of a valid PatchBay resource slug.
pub const MAX_SLUG_LEN: usize = 64;

/// Validated canonical identifier for a skill or prompt module.
///
/// Enforces `^[a-z0-9]+(-[a-z0-9]+)*$` (1..=64 ASCII bytes), guaranteeing that a `Slug`
/// can never contain path separators, `.`, `..`, NUL bytes, or uppercase characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Slug(String);

impl Slug {
    pub fn new(raw: impl Into<String>) -> Result<Self> {
        let s = raw.into();
        validate_slug(&s)?;
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn validate_slug(s: &str) -> Result<()> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Err(StoreError::InvalidSlug {
            slug: s.to_owned(),
            reason: "slug must not be empty",
        });
    }
    if bytes.len() > MAX_SLUG_LEN {
        return Err(StoreError::InvalidSlug {
            slug: s.to_owned(),
            reason: "slug exceeds maximum length of 64 characters",
        });
    }
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return Err(StoreError::InvalidSlug {
            slug: s.to_owned(),
            reason: "slug must start with a lowercase ASCII letter or digit",
        });
    }
    if !bytes[bytes.len() - 1].is_ascii_lowercase() && !bytes[bytes.len() - 1].is_ascii_digit() {
        return Err(StoreError::InvalidSlug {
            slug: s.to_owned(),
            reason: "slug must end with a lowercase ASCII letter or digit",
        });
    }

    let mut prev_hyphen = false;
    for &b in bytes {
        if b == b'-' {
            if prev_hyphen {
                return Err(StoreError::InvalidSlug {
                    slug: s.to_owned(),
                    reason: "slug must not contain consecutive hyphens",
                });
            }
            prev_hyphen = true;
        } else if b.is_ascii_lowercase() || b.is_ascii_digit() {
            prev_hyphen = false;
        } else {
            return Err(StoreError::InvalidSlug {
                slug: s.to_owned(),
                reason: "slug may contain only lowercase ASCII letters, digits, and single hyphens",
            });
        }
    }

    Ok(())
}

impl fmt::Display for Slug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Slug {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Slug {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<Slug> for String {
    fn from(slug: Slug) -> Self {
        slug.0
    }
}

impl TryFrom<String> for Slug {
    type Error = StoreError;

    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl TryFrom<&str> for Slug {
    type Error = StoreError;

    fn try_from(value: &str) -> Result<Self> {
        Self::new(value)
    }
}

impl FromStr for Slug {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self> {
        Self::new(s)
    }
}

/// Normalizes an arbitrary filename stem, directory name, or user-typed label into a valid [`Slug`].
///
/// - Converts ASCII letters to lowercase.
/// - Collapses runs of non-alphanumeric characters (spaces, underscores, dots, punctuation)
///   into single hyphens `-`.
/// - Trims leading/trailing hyphens and truncates cleanly to [`MAX_SLUG_LEN`] (64 bytes).
/// - Returns `None` if no ASCII alphanumeric characters remain.
pub fn normalize_slug(raw: &str) -> Option<Slug> {
    let mut out = String::with_capacity(raw.len().min(MAX_SLUG_LEN));
    let mut pending_hyphen = false;

    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_hyphen && !out.is_empty() {
                if out.len() + 1 >= MAX_SLUG_LEN {
                    break;
                }
                out.push('-');
            }
            if out.len() >= MAX_SLUG_LEN {
                break;
            }
            out.push(ch.to_ascii_lowercase());
            pending_hyphen = false;
        } else if !out.is_empty() {
            pending_hyphen = true;
        }
    }

    while out.ends_with('-') {
        out.pop();
    }

    if out.is_empty() {
        return None;
    }

    Slug::new(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_common_names() {
        assert_eq!(normalize_slug("reframe").unwrap().as_str(), "reframe");
        assert_eq!(normalize_slug("AGENTS").unwrap().as_str(), "agents");
        assert_eq!(
            normalize_slug("My_Cool Skill 2!").unwrap().as_str(),
            "my-cool-skill-2"
        );
        assert_eq!(
            normalize_slug("  --weird__name--  ").unwrap().as_str(),
            "weird-name"
        );
        assert_eq!(normalize_slug("___---!!!"), None);
    }

    #[test]
    fn truncates_long_names_without_trailing_hyphen() {
        let long = format!("{}-{}", "a".repeat(63), "bbbb");
        let slug = normalize_slug(&long).unwrap();
        assert!(slug.as_str().len() <= MAX_SLUG_LEN);
        assert!(!slug.as_str().ends_with('-'));
        assert_eq!(slug.as_str(), "a".repeat(63));
    }
}
