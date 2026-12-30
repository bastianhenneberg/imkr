//! `imkr connect`.

use anyhow::{Context, Result, bail};

use super::take_value;

use crate::plain::print_row;

/// `imkr connect`: other people's imkrs, paired once, that may send
/// messages here and get ours.
pub fn connect(args: &[String]) -> Result<()> {
    use crate::contacts;
    const USAGE: &str = "usage: imkr connect [invite [--renew NAME] \
                         | join URL [--as YOU] [--name THEM | --renew NAME] | brain PERSON [--name THEM] | fetch | inbox | accept ID | decline ID \
                         | trust NAME | untrust NAME | rm NAME]";
    let mut rest = args.to_vec();
    let own = take_value(&mut rest, "--as")?;
    let alias = take_value(&mut rest, "--name")?;
    let renew = take_value(&mut rest, "--renew")?;
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        [] | ["ls" | "list"] => list_contacts(),
        ["invite"] => {
            let (code, url) = contacts::invite(renew.as_deref())?;
            println!("Code {code}, good for 10 minutes. On the other machine:");
            println!();
            if let Some(name) = renew {
                print_row!("  imkr connect join {url} --renew NAME");
                println!();
                print_row!(
                    "NAME is what they call you. It asks for the code; {name} is reached \
                     encrypted then."
                );
            } else {
                print_row!("  imkr connect join {url}");
                println!();
                println!(
                    "It asks for the code. Both of you are contacts of each other then; messages \
                     ask first."
                );
            }
        }
        ["join", _, _] => bail!(crate::channel::CODE_IS_ASKED),
        ["join", url] => {
            let own = own.unwrap_or_else(contacts::own_name);
            let called = match (&alias, &renew) {
                (None, None) => contacts::As::TheirName,
                (Some(alias), None) => contacts::As::Alias(alias),
                (None, Some(name)) => contacts::As::Renewed(name),
                (Some(_), Some(_)) => bail!("--name names a new contact, --renew one you have"),
            };
            let contact = contacts::join(url, &own, called)?;
            print_row!(
                "{} is a contact now, they know you as {own}: `imkr msg {}:SESSION/PANE TEXT`",
                contact.name,
                contact.name
            );
        }
        ["brain", person] => {
            let contact = contacts::add_brain(person, alias.as_deref())?;
            print_row!(
                "{} is a contact through AI Brain: `imkr msg {}:SESSION/PANE TEXT`; \
                 their messages come here once they add you too",
                contact.name,
                contact.name
            );
        }
        ["fetch"] => {
            let n = contacts::fetch_brain()?;
            print_row!("{n} message(s) from AI Brain");
        }
        ["inbox"] => show_inbox(),
        ["accept", id] => print_row!("{}", contacts::accept(message_id(id)?)?),
        ["decline", id] => {
            contacts::decline(message_id(id)?)?;
            println!("thrown away");
        }
        ["trust", name] => {
            contacts::set_trusted(name, true)?;
            print_row!("messages from {name} are typed right away now");
        }
        ["untrust", name] => {
            contacts::set_trusted(name, false)?;
            print_row!("messages from {name} wait for you again");
        }
        ["rm" | "forget", name] => {
            contacts::remove(name)?;
            print_row!("{name} can no longer send here");
        }
        _ => bail!(USAGE),
    }
    Ok(())
}

/// `imkr connect`: the contacts, and how many of their messages wait.
fn list_contacts() {
    let contacts = crate::contacts::load();
    if contacts.is_empty() {
        println!("no contacts yet: `imkr connect invite` here, then `imkr connect join` there");
    }
    for c in &contacts {
        let trust = if c.renewal().is_some() {
            "from before encryption, nothing goes through: renew it"
        } else if c.trusted {
            "trusted, typed right away"
        } else {
            "asks first"
        };
        let via = match &c.brain {
            Some(person) => format!("AI Brain ({person})"),
            None => c.url.clone(),
        };
        print_row!("{:<16} {:<28} {trust}", c.name, via);
    }
    if let Some(how) = contacts.iter().find_map(crate::contacts::Contact::renewal) {
        print_row!("{how}.");
    }
    let waiting = crate::contacts::waiting().len();
    if waiting > 0 {
        print_row!("{waiting} message(s) wait: `imkr connect inbox`");
    }
}

/// `imkr connect inbox`: the messages from contacts that wait for a yes.
fn show_inbox() {
    let waiting = crate::contacts::waiting();
    if waiting.is_empty() {
        println!("no messages wait");
    }
    for m in waiting {
        print_row!(
            "#{} from {} to {} ({}):",
            m.id,
            m.from,
            m.to,
            crate::sidebar::age(std::time::Duration::from_secs(
                crate::remote::now().saturating_sub(m.at)
            ))
        );
        for line in m.text.lines() {
            print_row!("    {line}");
        }
    }
}

fn message_id(id: &str) -> Result<u64> {
    id.trim_start_matches('#')
        .parse()
        .with_context(|| format!("{id}: say the number `imkr connect inbox` shows"))
}
