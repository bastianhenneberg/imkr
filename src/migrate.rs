//! One-time renames of settings and state files from older releases.
//!
//! `imkr remote` was called `imkr web` up to 0.21.151, and its config keys
//! (`web`, `web_listen`) and state files (`web.log`, `web-devices.json`,
//! `web-seen.json`, `web-pairing.json`) kept that name up to 0.21.153. The
//! first imkr of a newer release renames them once, so paired devices and
//! the setting survive; nothing reads the old names afterwards.
//!
//! This can go after a few releases, once every machine has run one.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

/// Old config key → new one, at the top level of the config.
const KEYS: &[(&str, &str)] = &[("web", "remote"), ("web_listen", "remote_listen")];

/// Old state file → new one, in imkr's state directory.
const FILES: &[(&str, &str)] = &[
    ("web.log", "remote.log"),
    ("web-devices.json", "remote-devices.json"),
    ("web-seen.json", "remote-seen.json"),
    ("web-pairing.json", "remote-pairing.json"),
];

/// Renames the old keys in the user's config and the old state files.
pub fn run() -> Result<()> {
    let config = crate::config::path()?;
    let state = crate::persist::state_dir()?;
    web_to_remote(&config, &state)
}

/// The config at `config` and the state files in `state`: an old key or
/// file is renamed only when the new one does not exist yet; with both, the
/// new one wins and the old one stays as it is.
fn web_to_remote(config: &Path, state: &Path) -> Result<()> {
    if let Ok(text) = fs::read_to_string(config)
        && let Some(renamed) = renamed_keys(&text)
    {
        fs::write(config, renamed)
            .with_context(|| format!("failed to write {}", config.display()))?;
    }
    for (old, new) in FILES {
        let (old, new) = (state.join(old), state.join(new));
        if old.exists() && !new.exists() {
            fs::rename(&old, &new)
                .with_context(|| format!("failed to rename {}", old.display()))?;
        }
    }
    Ok(())
}

/// `text` with the old top-level keys renamed, every other line, comment
/// and the order untouched; `None` when there is nothing to rename or the
/// file does not parse (imkr says so when it loads it).
fn renamed_keys(text: &str) -> Option<String> {
    let table: toml::Table = text.parse().ok()?;
    let wanted: Vec<_> = KEYS
        .iter()
        .filter(|(old, new)| table.contains_key(*old) && !table.contains_key(*new))
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut top = true;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            top = false;
        }
        let renamed = top
            .then(|| {
                wanted.iter().find_map(|(old, new)| {
                    let rest = trimmed.strip_prefix(old)?;
                    rest.trim_start().starts_with('=').then(|| {
                        let indent = &line[..line.len() - trimmed.len()];
                        format!("{indent}{new}{rest}")
                    })
                })
            })
            .flatten();
        out.push_str(renamed.as_deref().unwrap_or(line));
    }
    // Only what was meant changed: the same table with the keys renamed.
    let mut expected = table;
    for (old, new) in &wanted {
        let value = expected.remove(*old)?;
        expected.insert((*new).to_owned(), value);
    }
    (out.parse::<toml::Table>().ok()? == expected).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir =
                crate::testdir::root().join(format!("imkr-migrate-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("state")).unwrap();
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const OLD: &str = "\
# my settings
theme = \"catppuccin\"
web = true   # phones
  web_listen = \"100.64.0.1:4657\"
name = \"desk\"

[review]
web = false
";

    const DEVICES: &str = r#"[{"name":"Pixel","token":"t0k3n","paired":1}]"#;

    #[test]
    fn old_config_and_files_get_the_new_names() {
        let dir = Dir::new("old");
        let (config, state) = (dir.0.join("config.toml"), dir.0.join("state"));
        fs::write(&config, OLD).unwrap();
        fs::write(state.join("web-devices.json"), DEVICES).unwrap();
        fs::write(state.join("web.log"), "paired device Pixel\n").unwrap();
        web_to_remote(&config, &state).unwrap();

        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            "\
# my settings
theme = \"catppuccin\"
remote = true   # phones
  remote_listen = \"100.64.0.1:4657\"
name = \"desk\"

[review]
web = false
"
        );
        let loaded = crate::config::Config::parse(&fs::read_to_string(&config).unwrap()).unwrap();
        assert!(loaded.remote);
        assert_eq!(loaded.remote_listen.as_deref(), Some("100.64.0.1:4657"));
        assert!(!state.join("web-devices.json").exists());
        assert!(!state.join("web.log").exists());
        let devices: Vec<_> = crate::remote::device_names(&state);
        assert_eq!(devices, ["Pixel"]);
        // A second run finds nothing to do.
        web_to_remote(&config, &state).unwrap();
        assert_eq!(crate::remote::device_names(&state), ["Pixel"]);
    }

    #[test]
    fn a_new_config_is_left_alone() {
        let dir = Dir::new("new");
        let (config, state) = (dir.0.join("config.toml"), dir.0.join("state"));
        let text = "remote = true\n# web = true\nremote_listen = \"127.0.0.1:1\"\n";
        fs::write(&config, text).unwrap();
        fs::write(state.join("remote-devices.json"), DEVICES).unwrap();
        web_to_remote(&config, &state).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), text);
        assert_eq!(crate::remote::device_names(&state), ["Pixel"]);
    }

    #[test]
    fn with_both_the_new_wins_and_the_old_stays() {
        let dir = Dir::new("both");
        let (config, state) = (dir.0.join("config.toml"), dir.0.join("state"));
        let text = "web = true\nremote = false\nweb_listen = \"10.0.0.1:1\"\n";
        fs::write(&config, text).unwrap();
        let newer = r#"[{"name":"Newer","token":"n","paired":2}]"#;
        fs::write(state.join("web-devices.json"), DEVICES).unwrap();
        fs::write(state.join("remote-devices.json"), newer).unwrap();
        web_to_remote(&config, &state).unwrap();

        // `remote` stays as it was; `web_listen` had no new key yet.
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            "web = true\nremote = false\nremote_listen = \"10.0.0.1:1\"\n"
        );
        assert!(
            !crate::config::Config::parse(&fs::read_to_string(&config).unwrap())
                .unwrap()
                .remote
        );
        assert_eq!(crate::remote::device_names(&state), ["Newer"]);
        assert_eq!(
            fs::read_to_string(state.join("web-devices.json")).unwrap(),
            DEVICES
        );
    }

    #[test]
    fn a_broken_config_is_not_touched() {
        let dir = Dir::new("broken");
        let (config, state) = (dir.0.join("config.toml"), dir.0.join("state"));
        let text = "web = true\nthis is not toml\n";
        fs::write(&config, text).unwrap();
        web_to_remote(&config, &state).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), text);
    }
}
