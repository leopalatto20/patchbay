use patchbay_core::{MAX_SLUG_LEN, Slug};

/// Normalizes an arbitrary filename stem or directory name into a valid PatchBay [`Slug`].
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
