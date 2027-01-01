//! `imkr hooks`: installing the agent hooks that report state.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

/// The Claude Code events that report the agent state, with the matcher
/// and the state each one sets. Waiting for the user is told by the
/// permission request and, with permissions skipped, by the notification
/// that a question or approval waits.
const HOOKS: &[(&str, &str, &str)] = &[
    ("SessionStart", "*", "idle"),
    ("UserPromptSubmit", "*", "working"),
    ("PreToolUse", "*", "working"),
    ("PermissionRequest", "*", "blocked"),
    (
        "Notification",
        "permission_prompt|elicitation_dialog",
        "blocked",
    ),
    ("Stop", "*", "idle"),
    ("StopFailure", "*", "failed"),
    ("SessionEnd", "*", "clear"),
];

/// The Codex events that report its state, as `HOOKS` for Claude Code.
/// Measured against Codex 0.163: its hooks run in the pane's
/// environment and pass the same JSON as Claude Code's (`session_id`,
/// `transcript_path`, `hook_event_name`, `prompt`), so imkr learns the
/// session `codex resume` needs. `SessionStart` comes with the first
/// prompt, not when Codex opens.
const CODEX_HOOKS: &[(&str, &str)] = &[
    ("SessionStart", "idle"),
    ("UserPromptSubmit", "working"),
    ("PreToolUse", "working"),
    ("PermissionRequest", "blocked"),
    ("Stop", "idle"),
];

/// The first Claude Code that knows `StopFailure`; older ones reject the
/// whole settings.json over the unknown key.
const STOP_FAILURE_SINCE: (u32, u32, u32) = (2, 1, 78);

/// The version in `claude --version` output, e.g. "2.1.20 (Claude Code)".
fn claude_version(output: &str) -> Option<(u32, u32, u32)> {
    let word = output.split_whitespace().next()?;
    let mut parts = word.split('.').map(|part| part.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// The versions of every `claude` on the PATH, oldest first: they all read
/// the same settings.json. Those that do not answer are left out.
fn claude_versions() -> Vec<((u32, u32, u32), PathBuf)> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    let mut found: Vec<_> = std::env::split_paths(&path)
        .map(|dir| dir.join("claude"))
        .filter(|program| program.is_file())
        .filter_map(|program| {
            let out = Command::new(&program).arg("--version").output().ok()?;
            Some((
                claude_version(&String::from_utf8_lossy(&out.stdout))?,
                program,
            ))
        })
        .collect();
    found.sort();
    found
}

/// The script the hooks run: finds imkr even where `~/.cargo/bin` is only
/// on the PATH of interactive shells, and does nothing outside imkr.
const HOOK_SCRIPT: &str = r#"#!/bin/sh
# imkr: reports the agent's state (working, blocked, idle) to the imkr
# pane it runs in. Installed by `imkr hooks --install`. Does nothing outside imkr.

[ -n "${IMKR_PANE:-}" ] || exit 0
bin="$(command -v imkr 2>/dev/null || echo "$HOME/.cargo/bin/imkr")"
[ -x "$bin" ] || bin="$HOME/.local/bin/imkr"
[ -x "$bin" ] || exit 0
exec "$bin" status "$@"
"#;

/// The extension that makes pi report its state, as the hooks do for
/// Claude Code; `imkr hooks --install` puts it into pi's extensions.
const PI_EXTENSION: &str = include_str!("../../integrations/pi/imkr-agent-state.ts");

/// Puts `PI_EXTENSION` into `~/.pi/agent/extensions/` when pi is set up
/// here. Where it went, `None` without pi.
fn install_pi_extension(home: &Path) -> Result<Option<std::path::PathBuf>> {
    let agent = home.join(".pi/agent");
    if !agent.is_dir() {
        return Ok(None);
    }
    let path = agent.join("extensions/imkr-agent-state.ts");
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    std::fs::write(&path, PI_EXTENSION)?;
    Ok(Some(path))
}

/// An entry of settings.json that runs `report` with `state` at `event`. A
/// permission request waits there for the user's answer in imkr, which lets
/// it go a little before Claude Code would end it.
fn claude_hook(event: &str, matcher: &str, report: &str, state: &str) -> serde_json::Value {
    let (wait, timeout) = if event == "PermissionRequest" {
        (" --wait", crate::app::LEAVE_WAITS.as_secs() + 10)
    } else {
        ("", 10)
    };
    serde_json::json!({ "matcher": matcher, "hooks": [{
        "type": "command",
        "command": format!("{report} {state}{wait}"),
        "timeout": timeout,
    }]})
}

/// `imkr hooks [--install]`: the Claude Code hook config that reports the
/// agent state; `--install` puts it into `~/.claude` right away.
pub fn hooks(args: &[String]) -> Result<()> {
    if args.iter().any(|a| a == "--install") {
        return install_hooks();
    }
    let mut config = serde_json::Map::new();
    for &(event, matcher, state) in HOOKS {
        config.insert(
            event.to_owned(),
            serde_json::json!([claude_hook(event, matcher, "imkr status", state)]),
        );
    }
    let config = serde_json::json!({ "hooks": config });
    println!("{}", serde_json::to_string_pretty(&config)?);
    eprintln!(
        "\nAdd this to ~/.claude/settings.json (merge it with hooks you already have),\n\
         or let `imkr hooks --install` do it. Outside imkr the hooks do nothing."
    );
    Ok(())
}

/// Writes the hook script to `~/.claude/hooks/imkr-agent-state.sh` and
/// puts its hooks into `~/.claude/settings.json`, replacing imkr's own from
/// before and keeping every other hook. The settings are backed up first.
fn install_hooks() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let home = std::path::PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let claude = home.join(".claude");
    let script = claude.join("hooks/imkr-agent-state.sh");
    std::fs::create_dir_all(script.parent().expect("has a parent"))?;
    std::fs::write(&script, HOOK_SCRIPT)?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;

    let path = claude.join("settings.json");
    let mut settings: serde_json::Value = match std::fs::read_to_string(&path) {
        Ok(text) => {
            std::fs::write(claude.join("settings.json.bak-imkr"), &text)?;
            serde_json::from_str(&text)
                .with_context(|| format!("cannot read {}", path.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => return Err(e.into()),
    };
    let hooks = without_our_hooks(&mut settings, "settings.json")?;
    let old = claude_versions()
        .into_iter()
        .find(|(version, _)| *version < STOP_FAILURE_SINCE);
    let ours = format!("sh '{}'", script.display());
    for &(event, matcher, state) in HOOKS {
        if event == "StopFailure" && old.is_some() {
            continue;
        }
        let entry = hooks.entry(event).or_insert_with(|| serde_json::json!([]));
        if let Some(groups) = entry.as_array_mut() {
            groups.push(claude_hook(event, matcher, &ours, state));
        }
    }
    std::fs::write(&path, serde_json::to_string_pretty(&settings)? + "\n")?;
    println!(
        "hooks installed: {} and {} (backup: settings.json.bak-imkr)",
        script.display(),
        path.display()
    );
    println!("Claude Code sessions started from now on report their state to imkr.");
    if let Some(((major, minor, patch), program)) = old {
        println!(
            "Left out StopFailure: {} is Claude Code {major}.{minor}.{patch}, which rejects it \
             (it came in 2.1.78). Errors show as failed from the screen instead; update that \
             claude and run `imkr hooks --install` again.",
            program.display()
        );
    }
    if let Some(extension) = install_pi_extension(&home)? {
        println!(
            "pi extension installed: {}; pi started from now on reports its state too.",
            extension.display()
        );
    }
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    if let Some(path) = install_codex_hooks(&codex)? {
        println!(
            "Codex hooks installed: {} (backup: hooks.json.bak-imkr). Codex asks once to \
             trust them (\"Hooks need review\": t trusts all); from then on it tells imkr its \
             session, so a restart picks up the same conversation, and fetches its messages \
             at the end of a turn instead of having them typed in.",
            path.display()
        );
    }
    Ok(())
}

/// The `hooks` object of a hook config (Claude Code's settings.json,
/// Codex's hooks.json) without imkr's own hooks from before, whatever they
/// looked like. Every other hook stays where it is: Codex trusts its hooks
/// by position, and moving a foreign one would ask for it again.
fn without_our_hooks<'a>(
    config: &'a mut serde_json::Value,
    file: &str,
) -> Result<&'a mut serde_json::Map<String, serde_json::Value>> {
    let hooks = config
        .as_object_mut()
        .with_context(|| format!("{file} is no JSON object"))?
        .entry("hooks")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .with_context(|| format!("\"hooks\" in {file} is no object"))?;
    let ours =
        |command: &str| command.contains("imkr-agent-state") || command.starts_with("imkr status");
    for groups in hooks.values_mut() {
        if let Some(groups) = groups.as_array_mut() {
            for group in groups.iter_mut() {
                if let Some(list) = group["hooks"].as_array_mut() {
                    list.retain(|h| !h["command"].as_str().is_some_and(ours));
                }
            }
            groups.retain(|g| g["hooks"].as_array().is_none_or(|list| !list.is_empty()));
        }
    }
    hooks.retain(|_, groups| groups.as_array().is_none_or(|g| !g.is_empty()));
    Ok(hooks)
}

/// Puts `CODEX_HOOKS` into `hooks.json` in `codex`, Codex's directory
/// (`$CODEX_HOME`, else `~/.codex`), when Codex is set up here, with the
/// hook script beside it. Where they went, `None` without Codex.
fn install_codex_hooks(codex: &Path) -> Result<Option<PathBuf>> {
    use std::os::unix::fs::PermissionsExt;
    if !codex.is_dir() {
        return Ok(None);
    }
    let script = codex.join("imkr-agent-state.sh");
    std::fs::write(&script, HOOK_SCRIPT)?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    let path = codex.join("hooks.json");
    let mut config: serde_json::Value = match std::fs::read_to_string(&path) {
        Ok(text) => {
            std::fs::write(codex.join("hooks.json.bak-imkr"), &text)?;
            serde_json::from_str(&text)
                .with_context(|| format!("cannot read {}", path.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => return Err(e.into()),
    };
    let hooks = without_our_hooks(&mut config, "hooks.json")?;
    for (event, line) in codex_hook_commands(&script) {
        let entry = hooks.entry(event).or_insert_with(|| serde_json::json!([]));
        if let Some(groups) = entry.as_array_mut() {
            groups.push(serde_json::json!({ "hooks": [{
                "type": "command",
                "command": line,
                "timeout": 10,
            }]}));
        }
    }
    std::fs::write(&path, serde_json::to_string_pretty(&config)? + "\n")?;
    Ok(Some(path))
}

/// The command each Codex hook event runs: the script with the state and
/// `--agent codex`, which `status` reads as the agent it reports for.
fn codex_hook_commands(script: &Path) -> Vec<(&'static str, String)> {
    CODEX_HOOKS
        .iter()
        .map(|&(event, state)| {
            (
                event,
                format!("sh '{}' {state} --agent codex", script.display()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codex's hooks go in beside the ones already there (herdr's here),
    /// which keep their place: Codex trusts hooks by position.
    #[test]
    fn codex_hooks_join_the_ones_there() {
        let dir = crate::testdir::root().join(format!("imkr-codex-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            install_codex_hooks(&dir).unwrap().is_none(),
            "no Codex, nothing"
        );
        std::fs::create_dir_all(&dir).unwrap();
        let herdr = serde_json::json!({ "hooks": { "Stop": [{ "hooks": [{
            "type": "command", "command": "bash herdr-agent-state.sh idle", "timeout": 10,
        }]}]}});
        std::fs::write(dir.join("hooks.json"), herdr.to_string()).unwrap();
        // Twice: the second one replaces imkr's own instead of adding them again.
        install_codex_hooks(&dir).unwrap();
        let path = install_codex_hooks(&dir).unwrap().unwrap();
        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let stop = config["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2, "{stop:?}");
        assert_eq!(
            stop[0]["hooks"][0]["command"],
            "bash herdr-agent-state.sh idle"
        );
        let ours = stop[1]["hooks"][0]["command"].as_str().unwrap();
        assert!(
            ours.ends_with("imkr-agent-state.sh' idle --agent codex"),
            "{ours}"
        );
        for (event, _) in CODEX_HOOKS {
            assert!(config["hooks"][event].is_array(), "{event}");
        }
        assert!(dir.join("imkr-agent-state.sh").is_file());
        assert!(dir.join("hooks.json.bak-imkr").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every other hook holds the agent up while it runs.
    #[test]
    fn only_the_permission_request_waits_for_the_user() {
        for &(event, matcher, state) in HOOKS {
            let entry = claude_hook(event, matcher, "imkr status", state);
            let hook = &entry["hooks"][0];
            let waits = event == "PermissionRequest";
            let command = hook["command"].as_str().unwrap();
            assert_eq!(command.ends_with(" --wait"), waits, "{event}: {command}");
            let timeout = hook["timeout"].as_u64().unwrap();
            assert_eq!(
                timeout > crate::app::LEAVE_WAITS.as_secs(),
                waits,
                "{event}"
            );
        }
    }

    #[test]
    fn old_claude_gets_no_stop_failure() {
        let old = claude_version("2.1.20 (Claude Code)").unwrap();
        assert!(old < STOP_FAILURE_SINCE);
        assert!(claude_version("2.1.304 (Claude Code)\n").unwrap() >= STOP_FAILURE_SINCE);
        assert!(claude_version("2.1.78").unwrap() >= STOP_FAILURE_SINCE);
        assert_eq!(claude_version("mise ERROR claude not found"), None);
        assert_eq!(claude_version(""), None);
    }
}
