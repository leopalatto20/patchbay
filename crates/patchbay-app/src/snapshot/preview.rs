use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use patchbay_adapters::render_single_file_prompts;
use patchbay_core::{
    AgentId, PromptModule, Slug, normalize_markdown_newlines, parse_prompt_md,
    render_prompt_with_passthrough_frontmatter,
};

use crate::snapshot::{KiroPreviewFile, PromptCard, agent_index};

/// Renders the exact single-file output (`GEMINI.md` or `AGENTS.md`) for an agent,
/// applying an optional unsaved editor draft `(slug, raw_markdown)` on top of `prompts`.
pub fn render_live_single_file(
    prompts: &[PromptCard],
    enabled: impl Fn(&PromptCard) -> bool,
    draft: Option<(&Slug, &str)>,
) -> (String, usize) {
    let mut modules: Vec<PromptModule> = Vec::new();
    for card in prompts {
        if !enabled(card) {
            continue;
        }
        let body = match draft {
            Some((draft_slug, raw)) if draft_slug == &card.slug => parse_prompt_md(&card.slug, raw)
                .map(|(_, _, body)| body)
                .unwrap_or_else(|_| raw.to_owned()),
            _ => card.body.clone(),
        };
        modules.push(PromptModule {
            slug: card.slug.clone(),
            title: card.title.clone(),
            order: card.position as u32,
            body,
            raw_markdown: String::new(),
            frontmatter_extra: BTreeMap::new(),
            enabled: BTreeSet::new(),
            source_path: PathBuf::new(),
        });
    }
    let count = modules.len();
    let refs: Vec<&PromptModule> = modules.iter().collect();
    (render_single_file_prompts(&refs), count)
}

/// Builds the live per-file preview list for Kiro (`~/.kiro/steering/patchbay-<slug>.md`),
/// applying an optional unsaved editor draft `(slug, raw_markdown)`.
pub fn render_live_kiro_files(
    prompts: &[PromptCard],
    enabled: impl Fn(&PromptCard) -> bool,
    draft: Option<(&Slug, &str)>,
) -> Vec<KiroPreviewFile> {
    let kiro_idx = agent_index(AgentId::Kiro);
    prompts
        .iter()
        .filter(|card| enabled(card))
        .map(|card| {
            let (rendered, draft_dirty) = match draft {
                Some((draft_slug, raw)) if draft_slug == &card.slug => {
                    let text = parse_prompt_md(&card.slug, raw)
                        .and_then(|(fm, _, body)| {
                            render_prompt_with_passthrough_frontmatter(&fm.extra, &body)
                        })
                        .unwrap_or_else(|_| normalize_markdown_newlines(raw));
                    (text, raw != card.raw_markdown)
                }
                _ => (card.kiro_rendered.clone(), false),
            };
            let bytes = rendered.len();
            KiroPreviewFile {
                slug: card.slug.clone(),
                title: card.title.clone(),
                filename: card.kiro_filename.clone(),
                rendered,
                bytes,
                dirty: card.dirty[kiro_idx] || draft_dirty,
            }
        })
        .collect()
}
