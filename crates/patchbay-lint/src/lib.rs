//! Custom AST linter for PatchBay that detects implicit state machines in Rust structs.
//!
//! Run directly via `cargo run -p patchbay-lint` or automatically via `cargo test --workspace`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use syn::{Attribute, Field, Fields, GenericArgument, Item, ItemStruct, PathArguments, Type};

/// One lint finding reported against a struct or field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub file: PathBuf,
    pub line: usize,
    pub rule: &'static str,
    pub struct_name: String,
    pub message: String,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}: [{}] struct `{}`: {}",
            self.file.display(),
            self.line,
            self.rule,
            self.struct_name,
            self.message
        )
    }
}

/// Scans all non-test Rust source files under `<workspace_root>/crates/` and returns any violations.
pub fn lint_workspace(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    let crates_dir = workspace_root.join("crates");
    let mut files = Vec::new();
    collect_source_files(&crates_dir, &mut files)
        .map_err(|e| format!("failed to walk {}: {e}", crates_dir.display()))?;
    files.sort();

    let mut violations = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file)
            .map_err(|e| format!("failed to read {}: {e}", file.display()))?;
        let rel = file
            .strip_prefix(workspace_root)
            .unwrap_or(&file)
            .to_path_buf();
        violations.extend(lint_source(&rel, &source)?);
    }
    Ok(violations)
}

/// Lints a single Rust source file for implicit state machine patterns.
pub fn lint_source(path: &Path, source: &str) -> Result<Vec<Violation>, String> {
    let syntax =
        syn::parse_file(source).map_err(|e| format!("failed to parse {}: {e}", path.display()))?;
    let lines: Vec<&str> = source.lines().collect();
    let mut violations = Vec::new();
    lint_items(path, &lines, &syntax.items, &mut violations);
    Ok(violations)
}

fn collect_source_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            // Skip integration/unit test directories and the linter crate itself.
            if name == "tests" || name == "target" || name == "patchbay-lint" {
                continue;
            }
            collect_source_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn lint_items(path: &Path, lines: &[&str], items: &[Item], out: &mut Vec<Violation>) {
    for item in items {
        match item {
            Item::Struct(item_struct) => {
                if !is_cfg_test(&item_struct.attrs) {
                    lint_struct(path, lines, item_struct, out);
                }
            }
            Item::Mod(item_mod) => {
                if !is_cfg_test(&item_mod.attrs)
                    && let Some((_, inner)) = &item_mod.content
                {
                    lint_items(path, lines, inner, out);
                }
            }
            _ => {}
        }
    }
}

fn lint_struct(path: &Path, lines: &[&str], s: &ItemStruct, out: &mut Vec<Violation>) {
    let Fields::Named(named) = &s.fields else {
        return;
    };

    // Clap CLI argument structs intentionally model independent boolean flags.
    if is_clap_args_struct(&s.attrs) {
        return;
    }

    let line = s.ident.span().start().line;
    let allowed = collect_allowed_rules(lines, line);
    let struct_name = s.ident.to_string();

    let fields: Vec<&Field> = named.named.iter().collect();

    let bool_fields: Vec<String> = fields
        .iter()
        .filter(|f| is_bool_type(&f.ty))
        .filter_map(|f| f.ident.as_ref().map(ToString::to_string))
        .collect();

    let option_fields: Vec<(&Field, String)> = fields
        .iter()
        .filter(|f| is_option_type(&f.ty))
        .filter_map(|f| f.ident.as_ref().map(|id| (*f, id.to_string())))
        .collect();

    // Rule 1: `multiple-state-bools`
    // Two or more `bool` fields on a struct (excluding explicit `*Options` config structs)
    // usually hide an implicit enum or mutually exclusive states.
    if bool_fields.len() >= 2
        && !struct_name.ends_with("Options")
        && !allowed.contains("multiple-state-bools")
    {
        out.push(Violation {
            file: path.to_path_buf(),
            line,
            rule: "multiple-state-bools",
            struct_name: struct_name.clone(),
            message: format!(
                "has {} boolean fields ({}); replace coupled flags with an explicit state enum",
                bool_fields.len(),
                bool_fields.join(", ")
            ),
        });
    }

    // Rule 2: `lifecycle-bool-with-option`
    // Combining a lifecycle/mode boolean (`creating_*`, `*_stopped`, `loaded`, `diverged`,
    // `drifted`, `adopts_*`, `is_*`, `confirming*`, `saving*`) with sibling `Option<_>` fields
    // creates representable invalid combinations.
    let lifecycle_bools: Vec<&String> = bool_fields
        .iter()
        .filter(|name| is_lifecycle_bool_name(name))
        .collect();
    if !lifecycle_bools.is_empty()
        && !option_fields.is_empty()
        && !struct_name.ends_with("Options")
        && !allowed.contains("lifecycle-bool-with-option")
    {
        let names: Vec<&str> = lifecycle_bools.iter().map(|s| s.as_str()).collect();
        out.push(Violation {
            file: path.to_path_buf(),
            line,
            rule: "lifecycle-bool-with-option",
            struct_name: struct_name.clone(),
            message: format!(
                "combines lifecycle bool(s) ({}) with Option field(s); fold them into a single state enum",
                names.join(", ")
            ),
        });
    }

    // Rule 3: `parallel-optional-state`
    // Storing an explicit `*Kind` tag field alongside 2+ sibling `Option<_>` payload fields
    // (like `entry_kind` + `content_hash: Option<_>` + `symlink_target: Option<_>`) lets
    // variant payloads drift out of sync with the tag.
    let kind_tags: Vec<String> = fields
        .iter()
        .filter(|f| is_kind_tag_field(f))
        .filter_map(|f| f.ident.as_ref().map(ToString::to_string))
        .collect();
    if !kind_tags.is_empty()
        && option_fields.len() >= 2
        && !allowed.contains("parallel-optional-state")
    {
        let opt_names: Vec<&str> = option_fields.iter().map(|(_, n)| n.as_str()).collect();
        out.push(Violation {
            file: path.to_path_buf(),
            line,
            rule: "parallel-optional-state",
            struct_name: struct_name.clone(),
            message: format!(
                "pairs tag field(s) ({}) with sibling Option payloads ({}); embed variant data directly in a tagged enum",
                kind_tags.join(", "),
                opt_names.join(", ")
            ),
        });
    }

    // Rule 4: `confirm-option-state`
    // Modeling two-step confirmation as `confirm_*: Option<T>` hides Idle/Armed transitions
    // and can accidentally alias multiple confirmation surfaces.
    if !allowed.contains("confirm-option-state") {
        for (field, name) in &option_fields {
            if name.starts_with("confirm_") {
                out.push(Violation {
                    file: path.to_path_buf(),
                    line: field.ident.as_ref().map_or(line, |i| i.span().start().line),
                    rule: "confirm-option-state",
                    struct_name: struct_name.clone(),
                    message: format!(
                        "encodes two-step confirmation in `{name}: Option<...>`; use an explicit confirmation enum"
                    ),
                });
            }
        }
    }

    // Rule 5: `stringly-typed-state`
    // Encoding UI/domain state in `Option<String>` fields named `expanded`, `selected_*`,
    // `active_*`, `mode`, `status`, `phase`, or `state`.
    if !allowed.contains("stringly-typed-state") {
        for (field, name) in &option_fields {
            if is_option_string_type(&field.ty) && is_stateful_field_name(name) {
                out.push(Violation {
                    file: path.to_path_buf(),
                    line: field.ident.as_ref().map_or(line, |i| i.span().start().line),
                    rule: "stringly-typed-state",
                    struct_name: struct_name.clone(),
                    message: format!(
                        "uses stringly-typed `{name}: Option<String>` for state; use a typed enum instead"
                    ),
                });
            }
        }
    }

    // Rule 6: `inflight-activity-split`
    // Keeping `inflight` counters alongside `activity` fields on a flat struct allows
    // `inflight == 0` with non-Idle activity (or vice versa).
    if !allowed.contains("inflight-activity-split") {
        let has_inflight = fields
            .iter()
            .any(|f| f.ident.as_ref().is_some_and(|i| i == "inflight"));
        let has_activity = fields
            .iter()
            .any(|f| f.ident.as_ref().is_some_and(|i| i == "activity"));
        if has_inflight && has_activity {
            out.push(Violation {
                file: path.to_path_buf(),
                line,
                rule: "inflight-activity-split",
                struct_name,
                message: "splits `inflight` counter and `activity` across separate fields; combine them into a `WorkerStatus` enum with `NonZeroUsize`".to_owned(),
            });
        }
    }
}

fn is_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        attr.meta
            .require_list()
            .is_ok_and(|list| list.tokens.to_string().contains("test"))
    })
}

fn is_clap_args_struct(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("derive") {
            return false;
        }
        attr.meta.require_list().is_ok_and(|list| {
            let tokens = list.tokens.to_string();
            tokens.contains("Args") || tokens.contains("Parser")
        })
    })
}

/// Scans comment lines immediately preceding `struct_line` (1-indexed) for
/// `// patchbay-lint: allow(rule-a, rule-b)` directives.
fn collect_allowed_rules(lines: &[&str], struct_line: usize) -> BTreeSet<String> {
    let mut allowed = BTreeSet::new();
    let mut idx = struct_line.saturating_sub(2); // line before the struct keyword
    while let Some(raw) = lines.get(idx) {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("// patchbay-lint: allow(")
            && let Some(end) = rest.find(')')
        {
            for rule in rest[..end].split(',') {
                let r = rule.trim();
                if !r.is_empty() {
                    allowed.insert(r.to_owned());
                }
            }
        } else if !trimmed.starts_with("//") && !trimmed.starts_with("#[") && !trimmed.is_empty() {
            break;
        }
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
    allowed
}

fn is_bool_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(tp) if tp.qself.is_none() && tp.path.is_ident("bool"))
}

fn is_option_type(ty: &Type) -> bool {
    let Type::Path(tp) = ty else {
        return false;
    };
    tp.qself.is_none()
        && tp
            .path
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "Option")
}

fn is_option_string_type(ty: &Type) -> bool {
    let Type::Path(tp) = ty else {
        return false;
    };
    let Some(seg) = tp.path.segments.last() else {
        return false;
    };
    if seg.ident != "Option" {
        return false;
    }
    let PathArguments::AngleBracketed(args) = &seg.arguments else {
        return false;
    };
    let Some(GenericArgument::Type(Type::Path(inner))) = args.args.first() else {
        return false;
    };
    inner.qself.is_none() && inner.path.is_ident("String")
}

fn is_kind_tag_field(field: &Field) -> bool {
    let Some(ident) = field.ident.as_ref() else {
        return false;
    };
    let name = ident.to_string();
    if !(name.ends_with("_kind") || name == "kind") {
        return false;
    }
    let Type::Path(tp) = &field.ty else {
        return false;
    };
    // Only flag `*EntryKind` or `*StateKind` / `*Mode` style tags paired with optional payloads,
    // excluding pure descriptor structs whose `resource_kind` is metadata alongside unrelated options.
    tp.path.segments.last().is_some_and(|seg| {
        let ty_name = seg.ident.to_string();
        ty_name.ends_with("EntryKind") || ty_name.ends_with("StateKind")
    })
}

fn is_lifecycle_bool_name(name: &str) -> bool {
    matches!(
        name,
        "loaded" | "loading" | "diverged" | "importable" | "one_click" | "drifted"
    ) || name.starts_with("creating_")
        || name.starts_with("editing_")
        || name.starts_with("saving_")
        || name.starts_with("confirming_")
        || name.starts_with("adopts_")
        || name.starts_with("is_")
        || name.ends_with("_stopped")
        || name.ends_with("_loading")
}

fn is_stateful_field_name(name: &str) -> bool {
    matches!(
        name,
        "expanded" | "mode" | "status" | "phase" | "state"
    ) || name.starts_with("selected_")
        || name.starts_with("active_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_multiple_state_bools() {
        let src = r#"
            struct UnmanagedCard {
                diverged: bool,
                importable: bool,
                one_click: bool,
            }
        "#;
        let v = lint_source(Path::new("test.rs"), src).unwrap();
        assert!(v.iter().any(|x| x.rule == "multiple-state-bools"), "{v:?}");
    }

    #[test]
    fn catches_lifecycle_bool_with_option() {
        let src = r#"
            struct EditorState {
                creating_prompt: bool,
                selected_prompt: Option<String>,
            }
        "#;
        let v = lint_source(Path::new("test.rs"), src).unwrap();
        assert!(
            v.iter().any(|x| x.rule == "lifecycle-bool-with-option"),
            "{v:?}"
        );
        assert!(
            v.iter().any(|x| x.rule == "stringly-typed-state"),
            "{v:?}"
        );
    }

    #[test]
    fn catches_parallel_optional_state() {
        let src = r#"
            struct ManagedEntry {
                entry_kind: ManagedEntryKind,
                content_hash: Option<String>,
                symlink_target: Option<PathBuf>,
            }
        "#;
        let v = lint_source(Path::new("test.rs"), src).unwrap();
        assert!(
            v.iter().any(|x| x.rule == "parallel-optional-state"),
            "{v:?}"
        );
    }

    #[test]
    fn catches_confirm_option_and_inflight_activity_split() {
        let src = r#"
            struct AppState {
                inflight: usize,
                activity: Activity,
                confirm_rollback_id: Option<String>,
                expanded: Option<String>,
            }
        "#;
        let v = lint_source(Path::new("test.rs"), src).unwrap();
        let rules: BTreeSet<&str> = v.iter().map(|x| x.rule).collect();
        assert!(rules.contains("inflight-activity-split"), "{v:?}");
        assert!(rules.contains("confirm-option-state"), "{v:?}");
        assert!(rules.contains("stringly-typed-state"), "{v:?}");
    }

    #[test]
    fn respects_allow_directive_and_clap_args() {
        let src = r#"
            #[derive(Debug, Args)]
            struct SyncArgs {
                adopt: bool,
                force: bool,
            }

            // patchbay-lint: allow(parallel-optional-state)
            struct WireDto {
                entry_kind: ManagedEntryKind,
                content_hash: Option<String>,
                symlink_target: Option<PathBuf>,
            }
        "#;
        let v = lint_source(Path::new("test.rs"), src).unwrap();
        assert!(v.is_empty(), "expected no violations, got {v:?}");
    }
}
