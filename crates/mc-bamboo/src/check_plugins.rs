//! Offline preflight of exactly the plugin directory used by the CLI.
use mc_bamboo_server::plugin_words::{self as words, Words};
use mc_bamboo_server::{PluginSource, PluginState, try_scan_plugins};
use std::{io, path::Path};

// Keep one line per record, including diagnostics from malformed manifests.
fn printable(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// 给服主看的说法，中英各一行。 / The owner's wording, one line per language.
fn say(words: &Words) {
    println!("  {}", printable(&words.zh));
    println!("  {}", printable(&words.en));
}

pub(super) fn run(root: &Path) -> io::Result<()> {
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an existing server directory",
        ));
    }
    let directory = mc_bamboo_server::portable::plugins(root)?;
    let plugins = try_scan_plugins(&directory)?;
    println!(
        "Plugin preflight: {}",
        printable(&directory.to_string_lossy())
    );
    let mut issues = 0;
    for plugin in &plugins {
        let outcome = match &plugin.state {
            PluginState::Ready => "ready".to_owned(),
            PluginState::Skipped { reason, .. } => {
                issues += 1;
                format!("skipped: {reason:?}")
            }
            _ => {
                return Err(io::Error::other(
                    "Unexpected runtime state during offline scan",
                ));
            }
        };
        let source = match &plugin.source {
            PluginSource::Directory { .. } => "directory",
            PluginSource::Archive { target, .. } => target,
        };
        println!(
            "[{outcome}] {} {} ({source}) {}",
            printable(&plugin.id),
            plugin.version,
            printable(&plugin.source.path().to_string_lossy())
        );
        if let PluginState::Skipped { detail, .. } = &plugin.state {
            println!("  {}", printable(detail));
        }
        if let Some(trouble) = words::trouble(plugin, &plugins) {
            say(&trouble.whole());
        }
        for dep in &plugin.dependencies {
            let kind = if dep.optional { "optional" } else { "requires" };
            println!("  {kind} {} {}", printable(&dep.id), dep.requirement);
        }
    }
    // 放错的文件只提醒，不算检查没过。 / Misplaced files get a remark; the check still passes.
    for stray in words::strays(&directory) {
        println!("[not a plugin] {}", printable(&stray.file));
        say(&stray.trouble.whole());
    }
    println!(
        "{} ready, {issues} skipped. No libraries loaded.",
        plugins.len() - issues
    );
    if issues == 0 {
        Ok(())
    } else {
        Err(io::Error::other("Plugin preflight found skipped packages"))
    }
}
