use std::sync::Arc;
use std::thread;

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::bindings::Command;
use crate::locks::Recover;
use crate::menu;
use crate::persist;
use crate::protocol::{self, Request};

use super::{
    Action, App, AppEvent, DIR_ROWS, Mode, NewStart, Place, Prompt, PromptFor, digit_char,
};

impl App {
    /// Asks where a new session goes when other machines are known, else
    /// straight for its name.
    pub(super) fn new_session(&mut self) {
        self.hosting = false;
        let (machines, _) = self.machine_choices();
        if machines.len() > 1 {
            self.mode = Mode::NewSessionWhere(0);
        } else {
            self.ask_session_name(None);
        }
    }

    pub(super) fn ask_session_name(&mut self, host: Option<String>) {
        self.prompt = Some(Prompt {
            purpose: PromptFor::NewSession(host),
            text: String::new(),
        });
        self.mode = Mode::Prompt;
    }

    /// The machines a session can be started on: this one, the one the
    /// user sits at if that is another, and every other one that answers.
    pub(super) fn machine_choices(&self) -> (Vec<Option<String>>, Vec<menu::MenuItem>) {
        let mut machines: Vec<Option<String>> = vec![None];
        if let Some(origin) = &self.origin {
            machines.push(Some(origin.host.clone()));
        }
        // Every machine of the user's, also one that does not answer or
        // was not reached yet: listed with why, not left out.
        let reasons = self.empty_hosts();
        for host in self
            .known_hosts()
            .into_iter()
            .map(|(h, _)| h)
            .chain(self.places.lock_ok().unreached.clone())
        {
            if !machines.contains(&Some(host.clone())) {
                machines.push(Some(host));
            }
        }
        // Machines of the tailnet not known yet, as suggestions after them.
        let known: Vec<String> = self.known_hosts().into_iter().map(|(h, _)| h).collect();
        let here = protocol::machine_name().to_lowercase();
        let suggested: Vec<String> = self
            .places
            .lock()
            .unwrap()
            .tailnet
            .iter()
            .filter(|peer| **peer != here && !known.contains(peer))
            .filter(|peer| !machines.contains(&Some((*peer).clone())))
            .cloned()
            .collect();
        let first_suggested = machines.len();
        machines.extend(suggested.into_iter().map(Some));
        // No NetBird peers: that network is shared with other people's
        // machines, and nobody installing imkr may see them all.
        let items = machines
            .iter()
            .enumerate()
            .map(|(i, host)| {
                let label = self
                    .machine_label(host.as_deref())
                    .unwrap_or_else(|| format!("⌂ {}", protocol::machine_name()));
                menu::MenuItem {
                    key: digit_char((i + 1) % 10),
                    title: label,
                    hint: if host.is_none() {
                        "this machine".into()
                    } else if let Some((_, why)) =
                        reasons.iter().find(|(h, _)| host.as_ref() == Some(h))
                    {
                        why.clone()
                    } else if i >= first_suggested {
                        "in your tailnet, not used with imkr yet".into()
                    } else {
                        String::new()
                    },
                    danger: false,
                    apart: false,
                    color: None,
                    group: if i >= first_suggested {
                        Some("Tailscale".to_owned())
                    } else {
                        None
                    },
                    marks: Vec::new(),
                }
            })
            .collect();
        (machines, items)
    }

    /// A new window in the chosen session: here right away, elsewhere after
    /// switching there, which the client asks for with `#new`.
    pub(super) fn new_window_where_key(&mut self, key: KeyEvent, selected: usize) -> Result<()> {
        let (places, _) = self.session_items();
        let count = places.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return Ok(());
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::NewWindowWhere((selected + count - 1) % count);
                return Ok(());
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::NewWindowWhere((selected + 1) % count);
                return Ok(());
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return Ok(()),
        };
        self.mode = Mode::Normal;
        let Some(place) = places.get(pick) else {
            return Ok(());
        };
        if place.host.is_none() && place.name == protocol::session_name() {
            return self.run_command(Command::NewWorkspace);
        }
        if !self.active_caps().is_some_and(|caps| caps.windows) {
            self.flash = Some("this terminal's imkr is too old for that, it updates itself".into());
            return Ok(());
        }
        if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
            return Ok(());
        }
        self.switch_session(format!("{}#new", place.target()));
        Ok(())
    }

    /// The templates a new session can start from: this machine's, then
    /// those of the user's own machine it does not have. "empty" first.
    fn templates(&self) -> Vec<crate::template::Template> {
        let mut all = crate::template::load().0;
        if let Some(origin) = &self.origin {
            for template in &origin.templates {
                if !all.iter().any(|t| t.name == template.name) {
                    all.push(template.clone());
                }
            }
        }
        all
    }

    pub(super) fn template_choices(&self) -> (Vec<NewStart>, Vec<menu::MenuItem>) {
        let mut templates = vec![NewStart::Shell];
        templates.extend(self.templates().into_iter().map(NewStart::Template));
        // Last: Enter on "empty" stays what starts without a choice.
        if self.offer_keeper {
            templates.push(NewStart::Keeper);
        }
        let items = templates
            .iter()
            .enumerate()
            .map(|(i, start)| menu::MenuItem {
                key: digit_char((i + 1) % 10),
                title: match start {
                    NewStart::Shell => "empty".into(),
                    NewStart::Template(t) => t.title().to_owned(),
                    NewStart::Keeper => format!("{} keeper", crate::keeper::MARK),
                },
                hint: match start {
                    NewStart::Shell => "one shell".into(),
                    NewStart::Template(t) => t.summary(),
                    NewStart::Keeper => "an agent that steers bees, with the keeper skill".into(),
                },
                danger: false,
                apart: false,
                color: None,
                group: None,
                marks: Vec::new(),
            })
            .collect();
        (templates, items)
    }

    /// Asks for the template of the new session `place` when there are
    /// any, else goes there right away.
    pub(super) fn choose_template(&mut self, mut place: Place) {
        // A name is a label: a new session never opens another one
        // that had the name. One running under it gives the new one a
        // number; one that does not run is asked about.
        if self.session_runs(&place) {
            let free = self.free_session_name(&place);
            self.flash = Some(format!(
                "{} runs already: the new session is {free}",
                place.name
            ));
            place.name = free;
        } else if self.name_used(&place) {
            self.reuse = Some(place);
            self.mode = Mode::Confirm(Action::ReuseName);
            return;
        }
        self.choose_template_for(place);
    }

    /// Whether session `place` runs, not only is known: stopped, closed and
    /// archived ones do not hold their name.
    fn session_runs(&self, place: &Place) -> bool {
        let runs = |infos: &[protocol::SessionInfo]| {
            infos
                .iter()
                .any(|s| s.name == place.name && s.dormant.is_none())
        };
        let places = self.places.lock_ok();
        match &place.host {
            None => place.name == protocol::session_name() || runs(&places.local),
            Some(host) => places
                .hosts
                .iter()
                .any(|(h, sessions)| h == host && sessions.as_ref().is_ok_and(|s| runs(s))),
        }
    }

    /// Whether a session that does not run has the name of `place`:
    /// stopped, closed, or here also in the archive.
    fn name_used(&self, place: &Place) -> bool {
        self.dormant_of(place).is_some()
            || (place.host.is_none() && persist::archived().iter().any(|a| a.name == place.name))
    }

    /// `place`'s name, or with `-2`, `-3` … the first no session there has,
    /// running or not; the archive does not count.
    pub(super) fn free_session_name(&self, place: &Place) -> String {
        crate::keeper::free_name(&place.name, |name| {
            let other = Place {
                host: place.host.clone(),
                name: name.to_owned(),
                ..Default::default()
            };
            self.session_exists(&other) || self.session_runs(&other)
        })
    }

    /// `Action::ReuseName` answered: `fresh` starts a new session under the
    /// name, the old one going into the archive here; on another machine,
    /// whose imkr may not know an archive by id, under a free name instead.
    /// Not `fresh` brings the old one back, as picking it in the list does.
    pub(super) fn reuse_name(&mut self, fresh: bool) {
        let Some(mut place) = self.reuse.take() else {
            return;
        };
        if !fresh {
            self.go_to(&place);
            return;
        }
        if place.host.is_none() {
            match persist::set_aside(&place.name) {
                Ok(moved) => {
                    if !moved.is_empty() {
                        self.flash = Some(format!(
                            "the old {} is in the archive (Ctrl+B S, a), this one starts anew",
                            place.name
                        ));
                    }
                }
                Err(e) => {
                    self.flash = Some(format!("{} cannot be set aside: {e:#}", place.name));
                    return;
                }
            }
        } else {
            let free = self.free_session_name(&place);
            self.flash = Some(format!(
                "{} stays as it was there: the new session is {free}",
                place.name
            ));
            place.name = free;
        }
        self.choose_template_for(place);
    }

    /// The templates for new session `place`, or straight to its directory.
    fn choose_template_for(&mut self, place: Place) {
        // Offered where its skill is, that is where someone uses keepers;
        // looked up once here, the list is drawn every frame.
        self.offer_keeper = crate::keeper::has_skill_here(&self.config.default_agent);
        if self.templates().is_empty() && !self.offer_keeper {
            self.ask_session_dir(place, NewStart::Shell);
            return;
        }
        self.new_session = Some(place);
        self.mode = Mode::NewSessionTemplate(0);
    }

    /// Whether session `place` runs already, as far as this server knows.
    pub(super) fn session_exists(&self, place: &Place) -> bool {
        let places = self.places.lock_ok();
        match &place.host {
            None => {
                place.name == protocol::session_name()
                    || places.local.iter().any(|s| s.name == place.name)
            }
            Some(host) => places.hosts.iter().any(|(h, sessions)| {
                h == host
                    && sessions
                        .as_ref()
                        .is_ok_and(|s| s.iter().any(|s| s.name == place.name))
            }),
        }
    }

    pub(super) fn new_session_template_key(&mut self, key: KeyEvent, selected: usize) {
        let (templates, _) = self.template_choices();
        let count = templates.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.new_session = None;
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::NewSessionTemplate((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::NewSessionTemplate((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return,
        };
        self.mode = Mode::Normal;
        let Some(place) = self.new_session.take() else {
            return;
        };
        if let Some(start) = templates.get(pick).cloned() {
            self.ask_session_dir(place, start);
        }
    }

    /// Asks where session `place` starts, suggesting the template's root,
    /// else where the user is here, else the home directory there.
    fn ask_session_dir(&mut self, place: Place, start: NewStart) {
        let root = match &start {
            NewStart::Template(t) => t.root.as_ref(),
            _ => None,
        };
        let suggested = match (root, &place.host) {
            (Some(root), _) => root.replace("{session}", &place.name),
            (None, None) => self
                .panes
                .get(&self.ws.focus)
                .and_then(crate::pane::Pane::cwd)
                .map_or("~".into(), |cwd| crate::template::with_tilde(&cwd)),
            (None, Some(_)) => "~".into(),
        };
        self.prompt = Some(Prompt {
            purpose: PromptFor::SessionDir(place, start),
            text: suggested,
        });
        self.dir_pick = None;
        // Directories there may have changed since the last time.
        self.dir_lists.lock_ok().clear();
        self.mode = Mode::Prompt;
    }

    /// The directories where the directory prompt's text is typed, on the
    /// machine the session starts on; `None` while another machine is
    /// still asked, through ssh in the background.
    fn dir_names(&self) -> Option<Vec<String>> {
        let Some(Prompt {
            purpose: PromptFor::SessionDir(place, _),
            text,
        }) = &self.prompt
        else {
            return Some(Vec::new());
        };
        let parent = crate::template::split_dir(text).0.to_owned();
        let Some(host) = place.host.clone() else {
            return Some(crate::template::subdirs(&parent).unwrap_or_default());
        };
        let key = (host.clone(), parent.clone());
        let mut lists = self.dir_lists.lock_ok();
        if let Some(listed) = lists.get(&key) {
            return listed.clone();
        }
        lists.insert(key.clone(), None);
        let lists = Arc::clone(&self.dir_lists);
        let events = self.events.clone();
        thread::spawn(move || {
            let names = crate::client::remote_output(&host, &["dirs"], &parent)
                .ok()
                .and_then(|out| serde_json::from_str::<Vec<String>>(&out).ok())
                .unwrap_or_default();
            lists.lock_ok().insert(key, Some(names));
            // Draws the list.
            let _ = events.send(AppEvent::PtyOutput);
        });
        None
    }

    /// The directories the directory prompt's text may complete to.
    pub(super) fn dir_choices(&self) -> Option<Vec<String>> {
        let names = self.dir_names()?;
        let text = self.prompt.as_ref().map_or("", |p| p.text.as_str());
        let prefix = crate::template::split_dir(text).1;
        Some(
            crate::template::matching(&names, prefix)
                .into_iter()
                .cloned()
                .collect(),
        )
    }

    /// Tab and the arrows in the directory prompt: the arrows choose from
    /// the directories under it, Tab takes the chosen one, else completes
    /// like a shell; Enter takes the chosen one and then starts. False for
    /// keys the prompt handles itself.
    pub(super) fn dir_key(&mut self, key: KeyEvent) -> bool {
        let Some(Prompt {
            purpose: PromptFor::SessionDir(..),
            ..
        }) = &self.prompt
        else {
            return false;
        };
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                let count = self.dir_choices().map_or(0, |c| c.len().min(DIR_ROWS));
                self.dir_pick = match (self.dir_pick, key.code) {
                    _ if count == 0 => None,
                    (None, KeyCode::Down) => Some(0),
                    (None, _) => Some(count - 1),
                    (Some(i), KeyCode::Down) => Some((i + 1) % count),
                    (Some(i), _) => Some((i + count - 1) % count),
                };
                true
            }
            KeyCode::Tab => {
                let picked = self
                    .dir_pick
                    .and_then(|i| self.dir_choices()?.into_iter().nth(i));
                let names = self.dir_names();
                if let Some(prompt) = &mut self.prompt {
                    let parent = crate::template::split_dir(&prompt.text).0.to_owned();
                    match (picked, names) {
                        (Some(name), _) => prompt.text = format!("{parent}{name}/"),
                        (None, Some(names)) => {
                            prompt.text = crate::template::complete_with(&prompt.text, &names);
                        }
                        (None, None) => {}
                    }
                }
                self.dir_pick = None;
                true
            }
            KeyCode::Enter => {
                // A chosen directory is the one meant, then Enter starts as usual.
                let picked = self
                    .dir_pick
                    .and_then(|i| self.dir_choices()?.into_iter().nth(i));
                if let (Some(name), Some(prompt)) = (picked, &mut self.prompt) {
                    let parent = crate::template::split_dir(&prompt.text).0.to_owned();
                    prompt.text = format!("{parent}{name}");
                }
                self.dir_pick = None;
                false
            }
            _ => {
                // Typing changes what is listed.
                self.dir_pick = None;
                false
            }
        }
    }

    /// Starts session `place` from `template` and goes there: here right
    /// away, on another machine once it runs there.
    pub(super) fn start_from_template(
        &mut self,
        place: Place,
        template: &crate::template::Template,
    ) {
        // Without a root of its own it starts where the user is, on this
        // machine; elsewhere that directory means nothing.
        let here = match place.host {
            None => self
                .panes
                .get(&self.ws.focus)
                .and_then(crate::pane::Pane::cwd),
            Some(_) => None,
        };
        let saved = template.to_saved(&place.name, here.as_deref());
        match place.host.clone() {
            None => match crate::client::start_from(&place.name, saved) {
                Ok(_) => self.go_to(&place),
                // Names the session and why, see `client::restore_sessions`.
                Err(e) => self.flash = Some(format!("{e:#}")),
            },
            Some(host) => {
                if !self.active_caps().is_some_and(|caps| caps.hosts) {
                    self.go_to(&place);
                    return;
                }
                self.flash = Some(format!("starting {} on {host} …", place.name));
                let socket = self.socket.clone();
                let target = place.target();
                thread::spawn(move || {
                    let request = match crate::client::start_from_on(&host, &place.name, saved) {
                        Ok(_) => Request::Go { target },
                        Err(e) => Request::Flash {
                            text: format!("{} did not start on {host}: {e:#}", place.name),
                        },
                    };
                    let _ = crate::client::request_at(&socket, request);
                });
            }
        }
    }

    pub(super) fn new_session_where_key(&mut self, key: KeyEvent, selected: usize) {
        let (machines, _) = self.machine_choices();
        let count = machines.len().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::NewSessionWhere((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::NewSessionWhere((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char(c @ '1'..='9') => c as usize - '1' as usize,
            _ => return,
        };
        if let Some(Some(host)) = machines.get(pick)
            && self.places.lock_ok().unreached.contains(host)
        {
            crate::machines::reach_registered(host);
        }
        match machines.get(pick).cloned() {
            Some(host) if self.hosting => {
                self.mode = Mode::Normal;
                match host {
                    Some(host) => self.hosted_window(host),
                    None => self.switch_workspace(self.free_workspace().unwrap_or(9)),
                }
            }
            Some(host) => self.ask_session_name(host),
            None => {}
        }
    }

    /// Opens a window whose program runs on `host`, see `cli::new_hosted`,
    /// in the background: ssh may take a while.
    fn hosted_window(&mut self, host: String) {
        let Ok(exe) = crate::protocol::own_exe() else {
            return;
        };
        let socket = self.socket.clone();
        self.flash = Some(format!("opening a window on {host}…"));
        let _ = thread::Builder::new()
            .name("hosted-window".into())
            .spawn(move || {
                let output = std::process::Command::new(exe)
                    .args(["--host", &host, "new", "--focus"])
                    .env("IMKR_SOCKET", &socket)
                    .env_remove("IMKR_SESSION")
                    .stdin(std::process::Stdio::null())
                    .output();
                let message = match output {
                    Ok(o) if o.status.success() => return,
                    Ok(o) => String::from_utf8_lossy(&o.stderr).trim().to_owned(),
                    Err(e) => e.to_string(),
                };
                let _ = crate::client::request_at(
                    &socket,
                    Request::Flash {
                        text: format!("no window on {host}: {message}"),
                    },
                );
            });
    }
}
