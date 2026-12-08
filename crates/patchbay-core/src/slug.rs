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
