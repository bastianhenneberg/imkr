//! `imkr skill`: the skills imkr brings for agents.

use anyhow::{Context, Result, bail};

/// The guide for an agent in an imkr pane, as `imkr skill` prints it and
/// `--install` puts it into Claude Code's skills.
const SKILL: &str = include_str!("../../skills/imkr/SKILL.md");

/// The keeper's guide, for `imkr keeper` without AI Brain: a plain version of
/// the skill a keeper needs to know its job.
const KEEPER_SKILL: &str = include_str!("../../skills/keeper/SKILL.md");

/// `imkr skill [keeper] [--install]`
pub fn skill(args: &[String]) -> Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (name, install) = match words.as_slice() {
        [] => ("imkr", false),
        ["--install"] => ("imkr", true),
        ["keeper"] => ("keeper", false),
        ["keeper", "--install"] | ["--install", "keeper"] => ("keeper", true),
        _ => bail!("usage: imkr skill [keeper] [--install]"),
    };
    if !install {
        print!(
            "{}",
            if name == "keeper" {
                KEEPER_SKILL
            } else {
                SKILL
            }
        );
        return Ok(());
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    for line in install_skills(&home, name == "keeper")? {
        println!("{line}");
    }
    Ok(())
}

/// Writes the skills into `home/.claude/skills`: with `keeper_only` just the
/// keeper's, replacing what is there; else imkr's, and the keeper's where
/// none is yet — a keeper skill from elsewhere (AI Brain's) stays.
fn install_skills(home: &std::path::Path, keeper_only: bool) -> Result<Vec<String>> {
    let skills = home.join(".claude/skills");
    let write = |name: &str, text: &str| -> Result<String> {
        let dir = skills.join(name);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("SKILL.md");
        std::fs::write(&path, text)?;
        Ok(format!("installed {}", path.display()))
    };
    let mut said = Vec::new();
    if keeper_only {
        said.push(write("keeper", KEEPER_SKILL)?);
        return Ok(said);
    }
    said.push(write("imkr", SKILL)?);
    let keeper = skills.join("keeper").join("SKILL.md");
    if keeper.is_file() {
        said.push(format!(
            "kept {} (`imkr skill keeper --install` replaces it)",
            keeper.display()
        ));
    } else {
        said.push(write("keeper", KEEPER_SKILL)?);
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installing_brings_a_keeper_skill_but_keeps_one_from_elsewhere() {
        let home = crate::testdir::root().join(format!("imkr-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let keeper = home.join(".claude/skills/keeper/SKILL.md");
        install_skills(&home, false).unwrap();
        assert!(home.join(".claude/skills/imkr/SKILL.md").is_file());
        assert_eq!(std::fs::read_to_string(&keeper).unwrap(), KEEPER_SKILL);

        std::fs::write(&keeper, "---\nname: keeper\n---\nfrom AI Brain").unwrap();
        let said = install_skills(&home, false).unwrap();
        assert!(said[1].starts_with("kept "), "{said:?}");
        assert!(
            std::fs::read_to_string(&keeper)
                .unwrap()
                .ends_with("from AI Brain")
        );

        install_skills(&home, true).unwrap();
        assert_eq!(std::fs::read_to_string(&keeper).unwrap(), KEEPER_SKILL);
        let _ = std::fs::remove_dir_all(&home);
    }
}
