//! Roles for bees: who a bee is — its limits, the form of its evidence,
//! the skills it loads — as plain Markdown, put in front of its briefing.
//!
//! A role is a file `NAME.md` in one of three layers, the later winning:
//! the ones imkr brings (`src/roles/`), the user's (`roles/` beside the
//! config) and the project's (`.imkr/roles/` in the repository). A small
//! optional head between `---` lines may give a `description`, roles it
//! `inherits`, `skills` to load and an `agent` to suggest; without one the
//! file is only text. `--role a+b` combines roles in that order.
//!
//! `reviewer` is the checking role. Given `--commits`, imkr writes the
//! rest of its briefing itself (`src/reviewer.rs`) from the template
//! `reviewer.briefing.md`, found in the same layers.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The roles imkr brings.
const BUILT_IN: [(&str, &str); 4] = [
    ("builder", include_str!("roles/builder.md")),
    ("pentester", include_str!("roles/pentester.md")),
    ("reviewer", include_str!("roles/reviewer.md")),
    ("writer", include_str!("roles/writer.md")),
];

/// The checking role: with `--commits` imkr writes its briefing.
pub const REVIEWER: &str = "reviewer";

/// The template of the briefing imkr writes for a review bee.
const BRIEFING: &str = include_str!("roles/reviewer.briefing.md");
const BRIEFING_FILE: &str = "reviewer.briefing.md";

/// Where a role comes from; a later layer wins over an earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    #[serde(rename = "built-in")]
    BuiltIn,
    User,
    Project,
}

impl Layer {
    pub fn word(self) -> &'static str {
        match self {
            Self::BuiltIn => "built-in",
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

/// The optional head of a role file.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Head {
    pub description: Option<String>,
    pub inherits: Vec<String>,
    pub skills: Vec<String>,
    pub agent: Option<String>,
}

/// One role file as read.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Role {
    pub name: String,
    pub layer: Layer,
    /// The file; none for a built-in role.
    pub path: Option<PathBuf>,
    #[serde(flatten)]
    pub head: Head,
    #[serde(skip)]
    pub body: String,
}

/// The folders of the user's and the project's layer (either may be
/// missing).
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub user: Option<PathBuf>,
    pub project: Option<PathBuf>,
}

impl Places {
    /// The user's roles beside the config, and the project's in the
    /// repository `dir` is in (or `dir` itself outside one).
    pub fn here(dir: &Path) -> Self {
        let user = crate::config::path()
            .ok()
            .and_then(|p| Some(p.parent()?.join("roles")));
        Self {
            user,
            project: Some(project_root(dir).join(".imkr").join("roles")),
        }
    }

    fn dir(&self, layer: Layer) -> Option<&Path> {
        match layer {
            Layer::BuiltIn => None,
            Layer::User => self.user.as_deref(),
            Layer::Project => self.project.as_deref(),
        }
    }
}

/// The top of the git checkout `dir` is in, or `dir` outside one.
fn project_root(dir: &Path) -> PathBuf {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| dir.to_path_buf())
}

/// The name a role is asked for by: other names for the same role
/// (`pruefer` for `reviewer`) made the one, and refused if it is no file
/// name — `../x` must not reach outside the layer's folder.
fn canonical(word: &str) -> Result<&str> {
    let name = match word {
        "pruefer" | "prüfer" => REVIEWER,
        other => other,
    };
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("{word:?} is no role name: letters, digits, - and _");
    }
    Ok(name)
}

/// Splits a role file into its head and its text. A file that does not
/// begin with a `---` line has no head.
fn parse(text: &str, shown: &str) -> Result<(Head, String)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    if first.trim_end() != "---" {
        return Ok((Head::default(), text.to_owned()));
    }
    let mut head = Head::default();
    let mut used = first.len();
    let mut closed = false;
    for line in lines {
        used += line.len();
        let line = line.trim();
        if line == "---" {
            closed = true;
            break;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            bail!("{shown}: {line:?} in its head is no \"key: value\"");
        };
        let value = value.trim();
        match key.trim() {
            "description" => head.description = Some(unquote(value).to_owned()),
            "inherits" => head.inherits = list(value),
            "skills" => head.skills = list(value),
            "agent" => head.agent = Some(unquote(value).to_owned()).filter(|a| !a.is_empty()),
            other => bail!(
                "{shown}: its head knows description, inherits, skills and agent, not {other:?}"
            ),
        }
    }
    if !closed {
        bail!("{shown}: its head, begun with ---, has no closing --- line");
    }
    let body = text[used..].trim_start_matches(['\n', '\r']).to_owned();
    Ok((head, body))
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
}

/// `a, b`, `[a, b]` or `["a", "b"]` as a list.
fn list(value: &str) -> Vec<String> {
    let value = value
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(value);
    value
        .split(',')
        .map(|item| unquote(item.trim()).trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Role `name` as `layer` has it, if it has it.
fn read(places: &Places, layer: Layer, name: &str) -> Result<Option<Role>> {
    let (text, path) = match places.dir(layer) {
        None if layer == Layer::BuiltIn => {
            let Some((_, text)) = BUILT_IN.iter().find(|(n, _)| *n == name) else {
                return Ok(None);
            };
            ((*text).to_owned(), None)
        }
        None => return Ok(None),
        Some(dir) => {
            let path = dir.join(format!("{name}.md"));
            match std::fs::read_to_string(&path) {
                Ok(text) => (text, Some(path)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => {
                    return Err(e).with_context(|| format!("cannot read {}", path.display()));
                }
            }
        }
    };
    let shown = path.as_ref().map_or_else(
        || format!("the built-in role {name}"),
        |p| p.display().to_string(),
    );
    let (head, body) = parse(&text, &shown)?;
    Ok(Some(Role {
        name: name.to_owned(),
        layer,
        path,
        head,
        body,
    }))
}

const LAYERS: [Layer; 3] = [Layer::Project, Layer::User, Layer::BuiltIn];

/// The template of the review briefing from the latest layer that has a
/// `reviewer.briefing.md` that is not empty, with its file; else the
/// built-in one.
pub fn briefing(places: &Places) -> Result<(String, Option<PathBuf>)> {
    for layer in [Layer::Project, Layer::User] {
        let Some(dir) = places.dir(layer) else {
            continue;
        };
        let path = dir.join(BRIEFING_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) if !text.trim().is_empty() => return Ok((text, Some(path))),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }
    Ok((BRIEFING.to_owned(), None))
}

/// Role `name` from the latest layer that has it, below `under` if given.
fn find_below(places: &Places, name: &str, under: Option<Layer>) -> Result<Option<Role>> {
    for layer in LAYERS {
        if under.is_some_and(|u| layer >= u) {
            continue;
        }
        if let Some(role) = read(places, layer, name)? {
            return Ok(Some(role));
        }
    }
    Ok(None)
}

/// Role `word`, from the latest layer that has it; an unknown one is an
/// error that lists the roles there are.
pub fn find(places: &Places, word: &str) -> Result<Role> {
    let name = canonical(word)?;
    match find_below(places, name, None)? {
        Some(role) => Ok(role),
        None => bail!(
            "no role {word:?}: there are {} (imkr roles shows where each comes from)",
            names(places).join(", ")
        ),
    }
}

/// The names of all roles, in every layer, sorted.
fn names(places: &Places) -> Vec<String> {
    let mut names: Vec<String> = BUILT_IN.iter().map(|(n, _)| (*n).to_owned()).collect();
    for layer in [Layer::User, Layer::Project] {
        let Some(dir) = places.dir(layer) else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "md")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && canonical(stem).is_ok_and(|c| c == stem)
            {
                names.push(stem.to_owned());
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// A role as `imkr roles` lists it: the one that counts, and the layers
/// below it that it hides.
#[derive(Debug, serde::Serialize)]
pub struct Listed {
    #[serde(flatten)]
    pub role: Role,
    pub hides: Vec<Layer>,
}

/// Every role there is, with the layer that counts for it.
pub fn list_all(places: &Places) -> Result<Vec<Listed>> {
    let mut all = Vec::new();
    for name in names(places) {
        let mut found = Vec::new();
        for layer in LAYERS {
            if let Some(role) = read(places, layer, &name)? {
                found.push(role);
            }
        }
        let mut found = found.into_iter();
        if let Some(role) = found.next() {
            all.push(Listed {
                role,
                hides: found.map(|r| r.layer).collect(),
            });
        }
    }
    Ok(all)
}

/// Roles asked for together, each after the roles it inherits, each once.
#[derive(Debug)]
pub struct Chosen {
    pub roles: Vec<Role>,
    /// The skills their heads name, each once, in order.
    pub skills: Vec<String>,
    /// The agent suggested by the last role that suggests one.
    pub agent: Option<String>,
}

impl Chosen {
    /// Whether `reviewer` is among them: imkr writes the briefing then.
    pub fn review(&self) -> bool {
        self.roles.iter().any(|r| r.name == REVIEWER)
    }

    /// The text that goes in front of the briefing: every role's text,
    /// then the skills to load.
    pub fn text(&self) -> String {
        let mut parts: Vec<String> = self
            .roles
            .iter()
            .map(|r| r.body.trim().to_owned())
            .filter(|b| !b.is_empty())
            .collect();
        if !self.skills.is_empty() {
            parts.push(format!(
                "Skills to load: {}. An agent without skills of its own reads each one's \
                 SKILL.md as text.",
                self.skills.join(", ")
            ));
        }
        parts.join("\n\n")
    }
}

/// `spec` (`builder`, `pentester+android`) as the roles it means.
pub fn choose(places: &Places, spec: &str) -> Result<Chosen> {
    let mut chosen = Chosen {
        roles: Vec::new(),
        skills: Vec::new(),
        agent: None,
    };
    for word in spec.split('+') {
        let role = find(places, word.trim())?;
        add(places, role, &mut chosen, &mut Vec::new())?;
    }
    Ok(chosen)
}

/// Adds `role` after what it inherits, unless it is there already.
/// `path` holds the roles being added, to refuse a circle.
fn add(
    places: &Places,
    role: Role,
    chosen: &mut Chosen,
    path: &mut Vec<(String, Layer)>,
) -> Result<()> {
    let key = (role.name.clone(), role.layer);
    if chosen
        .roles
        .iter()
        .any(|r| r.name == role.name && r.layer == role.layer)
    {
        return Ok(());
    }
    if path.contains(&key) {
        let circle: Vec<String> = path.iter().map(|(n, _)| n.clone()).collect();
        bail!(
            "the roles inherit in a circle: {} -> {}",
            circle.join(" -> "),
            role.name
        );
    }
    path.push(key);
    for word in &role.head.inherits {
        let name = canonical(word)?;
        // Its own name: the same role one layer further down, to add to
        // it rather than replace it.
        let parent = if name == role.name {
            find_below(places, name, Some(role.layer))?.with_context(|| {
                format!(
                    "the {} role {} inherits {name}, which no layer below has",
                    role.layer.word(),
                    role.name
                )
            })?
        } else {
            find(places, name).with_context(|| format!("inherited by the role {}", role.name))?
        };
        add(places, parent, chosen, path)?;
    }
    path.pop();
    for skill in &role.head.skills {
        if !chosen.skills.contains(skill) {
            chosen.skills.push(skill.clone());
        }
    }
    if role.head.agent.is_some() {
        chosen.agent.clone_from(&role.head.agent);
    }
    chosen.roles.push(role);
    Ok(())
}

/// `imkr roles [--dir DIR] [--json]` and `imkr roles show ROLE[+ROLE…]
/// [--dir DIR]`.
pub fn command(args: &[String]) -> Result<()> {
    use crate::cli::{take_flag, take_value};
    const USAGE: &str = "usage: imkr roles [--dir DIR] [--json]\n       \
                         imkr roles show ROLE[+ROLE…] [--dir DIR]";
    if crate::cli::wants_help(args) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut rest = args.to_vec();
    let dir = match take_value(&mut rest, "--dir")? {
        Some(dir) => crate::template::home_dir(Path::new(&dir)),
        None => std::env::current_dir()?,
    };
    let json = take_flag(&mut rest, "--json");
    let places = Places::here(&dir);
    match rest.as_slice() {
        [] => {
            let all = list_all(&places)?;
            if json {
                println!("{}", serde_json::to_string(&all)?);
            } else {
                print!("{}", listing(&all));
            }
        }
        [show, spec] if show == "show" && !json => {
            let chosen = choose(&places, spec)?;
            if chosen.review() {
                eprintln!(
                    "with --commits imkr writes the rest of a reviewer's briefing: \
                     imkr spawn NAME --role reviewer --commits A..B --print shows it"
                );
            }
            if let Some(agent) = &chosen.agent {
                eprintln!("suggests the agent {agent}");
            }
            println!("{}", chosen.text());
        }
        _ => bail!(USAGE),
    }
    Ok(())
}

/// The roles as lines: name, layer, file, what it is.
fn listing(all: &[Listed]) -> String {
    let width = all.iter().map(|l| l.role.name.len()).max().unwrap_or(0);
    let mut out = String::new();
    for Listed { role, hides } in all {
        let mut line = format!("{:width$}  {:8}", role.name, role.layer.word());
        if let Some(path) = &role.path {
            let _ = write!(line, "  {}", path.display());
        }
        if !hides.is_empty() {
            let hidden: Vec<&str> = hides.iter().map(|l| l.word()).collect();
            let _ = write!(line, " (over {})", hidden.join(", "));
        }
        out.push_str(&line);
        out.push('\n');
        let mut about = Vec::new();
        if let Some(description) = &role.head.description {
            about.push(description.clone());
        }
        if !role.head.inherits.is_empty() {
            about.push(format!("inherits {}", role.head.inherits.join(", ")));
        }
        if !role.head.skills.is_empty() {
            about.push(format!("skills {}", role.head.skills.join(", ")));
        }
        if let Some(agent) = &role.head.agent {
            about.push(format!("agent {agent}"));
        }
        if !about.is_empty() {
            let _ = writeln!(out, "{:width$}  {}", "", about.join("; "));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two empty layer folders of a test's own.
    fn places(name: &str) -> Places {
        let root = crate::testdir::root().join(format!("imkr-roles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let places = Places {
            user: Some(root.join("user")),
            project: Some(root.join("project")),
        };
        std::fs::create_dir_all(places.user.as_ref().unwrap()).unwrap();
        std::fs::create_dir_all(places.project.as_ref().unwrap()).unwrap();
        places
    }

    fn put(places: &Places, layer: Layer, name: &str, text: &str) {
        std::fs::write(places.dir(layer).unwrap().join(format!("{name}.md")), text).unwrap();
    }

    #[test]
    fn the_later_layer_wins() {
        let places = places("layers");
        assert_eq!(find(&places, "builder").unwrap().layer, Layer::BuiltIn);
        put(&places, Layer::User, "builder", "user builder\n");
        let role = find(&places, "builder").unwrap();
        assert_eq!(
            (role.layer, role.body.as_str()),
            (Layer::User, "user builder\n")
        );
        put(&places, Layer::Project, "builder", "project builder\n");
        let role = find(&places, "builder").unwrap();
        assert_eq!(
            (role.layer, role.body.as_str()),
            (Layer::Project, "project builder\n")
        );
        // A role only the user has is found too; the project's hides it.
        put(&places, Layer::User, "android", "user android\n");
        assert_eq!(find(&places, "android").unwrap().layer, Layer::User);
        let all = list_all(&places).unwrap();
        let builder = all.iter().find(|l| l.role.name == "builder").unwrap();
        assert_eq!(builder.hides, vec![Layer::User, Layer::BuiltIn]);
        let listed = listing(&all);
        assert!(listed.contains("(over user, built-in)"), "{listed}");
        assert!(listed.contains("android"), "{listed}");
    }

    #[test]
    fn roles_combine_in_order_each_once() {
        let places = places("combine");
        put(
            &places,
            Layer::Project,
            "android",
            "---\ninherits: builder\nskills: [android-app-setup, \"android-security\"]\n---\nAndroid rules.\n",
        );
        put(
            &places,
            Layer::User,
            "rust",
            "---\nskills: rust-mobile-core, android-security\nagent: codex\n---\nRust rules.\n",
        );
        let chosen = choose(&places, "builder+android+rust").unwrap();
        let names: Vec<&str> = chosen.roles.iter().map(|r| r.name.as_str()).collect();
        // android inherits builder, which is there already: once.
        assert_eq!(names, ["builder", "android", "rust"]);
        assert_eq!(
            chosen.skills,
            ["android-app-setup", "android-security", "rust-mobile-core"]
        );
        assert_eq!(chosen.agent.as_deref(), Some("codex"));
        let text = chosen.text();
        let builder = text.find("# Role: builder").unwrap();
        let android = text.find("Android rules.").unwrap();
        let rust = text.find("Rust rules.").unwrap();
        let skills = text
            .find("Skills to load: android-app-setup, android-security, rust-mobile-core.")
            .unwrap();
        assert!(
            builder < android && android < rust && rust < skills,
            "{text}"
        );
        // The order given is the order of the text; inherited roles first.
        let chosen = choose(&places, "android+pentester").unwrap();
        let names: Vec<&str> = chosen.roles.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["builder", "android", "pentester"]);
        assert!(!chosen.review());
        assert!(choose(&places, "pruefer+android").unwrap().review());
    }

    #[test]
    fn a_role_without_a_head_is_its_text() {
        let places = places("head");
        put(
            &places,
            Layer::User,
            "plain",
            "# Plain\n\n---\nkey: not a head\n",
        );
        let role = find(&places, "plain").unwrap();
        assert_eq!(role.head, Head::default());
        assert_eq!(role.body, "# Plain\n\n---\nkey: not a head\n");
        put(
            &places,
            Layer::User,
            "headed",
            "---\ndescription: \"one line\"\n# a comment\nagent: pi\n---\n\nThe text.\n",
        );
        let role = find(&places, "headed").unwrap();
        assert_eq!(role.head.description.as_deref(), Some("one line"));
        assert_eq!(role.head.agent.as_deref(), Some("pi"));
        assert_eq!(role.body, "The text.\n");
        assert_eq!(choose(&places, "headed").unwrap().text(), "The text.");
        // A head that is not one is said, with the file.
        put(&places, Layer::User, "typo", "---\nskill: x\n---\nText\n");
        let error = find(&places, "typo").unwrap_err().to_string();
        assert!(
            error.contains("typo.md") && error.contains("\"skill\""),
            "{error}"
        );
        put(&places, Layer::User, "open", "---\nagent: pi\n");
        let error = find(&places, "open").unwrap_err().to_string();
        assert!(error.contains("no closing ---"), "{error}");
    }

    #[test]
    fn an_unknown_role_says_which_there_are() {
        let places = places("unknown");
        put(&places, Layer::Project, "android", "Android\n");
        let error = choose(&places, "builder+andriod").unwrap_err().to_string();
        assert!(
            error.contains("no role \"andriod\"")
                && error.contains("android, builder, pentester, reviewer, writer"),
            "{error}"
        );
        // An inherited one that is not there names who inherits it.
        put(
            &places,
            Layer::Project,
            "orphan",
            "---\ninherits: gone\n---\nx\n",
        );
        let error = format!("{:#}", choose(&places, "orphan").unwrap_err());
        assert!(
            error.contains("inherited by the role orphan") && error.contains("no role \"gone\""),
            "{error}"
        );
        // No way out of the layer's folder, and no empty name.
        std::fs::write(places.user.as_ref().unwrap().join("../secret.md"), "x").unwrap();
        let error = find(&places, "../secret").unwrap_err().to_string();
        assert!(error.contains("is no role name"), "{error}");
        assert!(choose(&places, "builder++writer").is_err());
    }

    #[test]
    fn a_role_extends_its_namesake_a_layer_down() {
        let places = places("extend");
        put(
            &places,
            Layer::Project,
            "builder",
            "---\ninherits: builder\n---\nAlso run the e2e suite.\n",
        );
        let chosen = choose(&places, "builder").unwrap();
        let layers: Vec<Layer> = chosen.roles.iter().map(|r| r.layer).collect();
        assert_eq!(layers, [Layer::BuiltIn, Layer::Project]);
        let text = chosen.text();
        assert!(
            text.starts_with("# Role: builder") && text.ends_with("Also run the e2e suite."),
            "{text}"
        );
        // The built-in one has nothing below it.
        put(
            &places,
            Layer::User,
            "solo",
            "---\ninherits: solo\n---\nx\n",
        );
        let error = choose(&places, "solo").unwrap_err().to_string();
        assert!(error.contains("which no layer below has"), "{error}");
    }

    #[test]
    fn roles_that_inherit_in_a_circle_are_refused() {
        let places = places("circle");
        put(&places, Layer::User, "a", "---\ninherits: b\n---\nA\n");
        put(&places, Layer::User, "b", "---\ninherits: a\n---\nB\n");
        let error = choose(&places, "a").unwrap_err().to_string();
        assert!(error.contains("circle: a -> b -> a"), "{error}");
    }

    #[test]
    fn the_review_briefing_comes_from_the_latest_layer() {
        let places = places("briefing");
        let (text, own) = briefing(&places).unwrap();
        assert!(own.is_none() && text.contains("{{range}}"));
        let user = places.user.as_ref().unwrap().join(BRIEFING_FILE);
        std::fs::write(&user, "User {{range}}\n").unwrap();
        assert_eq!(
            briefing(&places).unwrap(),
            ("User {{range}}\n".into(), Some(user))
        );
        let project = places.project.as_ref().unwrap().join(BRIEFING_FILE);
        std::fs::write(&project, "Project {{range}}\n").unwrap();
        assert_eq!(
            briefing(&places).unwrap(),
            ("Project {{range}}\n".into(), Some(project.clone()))
        );
        // An empty one is none, and it is no role of its own.
        std::fs::write(&project, " \n").unwrap();
        assert_eq!(briefing(&places).unwrap().0, "User {{range}}\n");
        assert!(
            list_all(&places)
                .unwrap()
                .iter()
                .all(|l| !l.role.name.contains('.'))
        );
    }

    /// The roles imkr brings read, and none names a place of one machine.
    #[test]
    fn the_built_in_roles_read() {
        for (name, text) in BUILT_IN {
            let role = find(&Places::default(), name).unwrap();
            assert!(role.head.description.is_some(), "{name}");
            assert!(
                role.body.starts_with(&format!("# Role: {name}\n")),
                "{name}"
            );
            assert!(
                !text.contains("/home/") && !text.contains("AI Brain"),
                "{name}"
            );
        }
    }

    /// The roles this repository brings for its own bees: `builder+android`
    /// resolves with the project's android role, its rules and skills in
    /// the text, and no role names a place or a person of one machine.
    #[test]
    fn the_repositorys_own_roles_read() {
        let places = Places {
            user: None,
            project: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join(".imkr/roles")),
        };
        let chosen = choose(&places, "builder+android").unwrap();
        let layers: Vec<(&str, Layer)> = chosen
            .roles
            .iter()
            .map(|r| (r.name.as_str(), r.layer))
            .collect();
        assert_eq!(
            layers,
            [("builder", Layer::BuiltIn), ("android", Layer::Project)]
        );
        assert_eq!(
            chosen.skills,
            ["android-app-setup", "rust-mobile-core", "android-security"]
        );
        let text = chosen.text();
        for rule in [
            "android/build.sh",
            "Firebase",
            "FLAG_SECURE",
            "pgrep -x",
            "-memory 2048",
        ] {
            assert!(text.contains(rule), "{rule}: {text}");
        }
        for listed in list_all(&places).unwrap() {
            let Some(path) = listed.role.path else {
                continue;
            };
            let raw = std::fs::read_to_string(&path).unwrap();
            for private in [
                "codingmachine",
                "macmachine",
                "laptop",
                "desktop",
                "Bastian",
                "AI Brain",
                "/home/",
            ] {
                assert!(!raw.contains(private), "{}: {private}", path.display());
            }
        }
    }
}
