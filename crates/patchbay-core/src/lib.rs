pub mod error;
pub mod frontmatter;
pub mod model;
pub mod paths;
pub mod prompt;
pub mod skill;
pub mod slug;
pub mod store;

pub use error::{
    DiagnosticKind, FrontmatterError, ResourceKind, Result, StoreDiagnostic, StoreError,
};
pub use frontmatter::{SplitFrontmatter, parse_yaml_mapping, split_frontmatter};
pub use model::{AgentId, AgentSettings, OnConflict, Scope, StoreSettings, StoreSnapshot, SyncStrategy};
pub use paths::{
    PathContext, ScopeLayout, StoreLayout, normalize_project_path, project_id_for_normalized,
    validate_relative_path,
};
pub use prompt::{PromptFrontmatter, PromptModule, format_prompt_markdown, parse_prompt_md};
pub use skill::{Skill, SkillFrontmatter, SkillMeta, parse_skill_md};
pub use slug::{MAX_SLUG_LEN, Slug};
pub use store::PatchbayStore;
pub use store::atomic::{atomic_write_bytes, copy_tree_safe};
pub use store::backup::DEFAULT_MAX_BACKUPS_PER_RESOURCE;
