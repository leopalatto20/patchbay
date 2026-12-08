use patchbay_adapters::{PromptTarget, builtin_adapters};
use patchbay_core::PathContext;

fn main() {
    let Some(ctx) = PathContext::system_default() else {
        eprintln!("error: could not determine HOME directory");
        std::process::exit(1);
    };

    println!("PatchBay discovery (read-only)");
    println!("  Store:         {}", ctx.patchbay_dir.display());
    println!("  Shared skills: {}", ctx.shared_skills_dir().display());
    println!();

    for adapter in builtin_adapters() {
        let d = adapter.discover(&ctx);
        let status = if d.installed { "detected" } else { "not found" };
        println!("{} [{}]", d.agent.display_name(), status);
        println!("  config: {}", d.config_root.display());
        println!("  skills: {} ({} found)", d.skills_dir.display(), d.discovered_skills.len());
        if !d.discovered_skills.is_empty() {
            println!("          {}", d.discovered_skills.join(", "));
        }
        match &d.prompt_target {
            PromptTarget::SingleFile { path, max_bytes } => {
                let exists = if path.exists() { "exists" } else { "missing" };
                match max_bytes {
                    Some(cap) => println!("  prompt: {} ({exists}, max {cap} bytes)", path.display()),
                    None => println!("  prompt: {} ({exists})", path.display()),
                }
            }
            PromptTarget::Directory { dir } => {
                let exists = if dir.exists() { "exists" } else { "missing" };
                println!("  prompt: {} ({exists}, multi-file)", dir.display());
            }
        }
    }
}
