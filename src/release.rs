//! Fetching a published release and putting it in place of this binary.
//!
//! The other half lives in `upgrade.rs`: that one hands a *running server* over
//! to a binary that is already on disk. This one gets the binary there, so
//! `imkr upgrade` is the two of them in a row.
//!
//! No HTTP crate on purpose — `curl`/`wget`, `tar` and `sha256sum` do it, the
//! same tools install.sh uses, and a terminal multiplexer has no business
//! pulling in a TLS stack for one request a month.
//!
//! An upgrade keeps the download in memory from the first byte to the last:
//! what is checked is what is unpacked and written in place of this binary.
//! In a folder of `/tmp` another account could swap it in between (#2089).

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::{Command, Output, Stdio};

const REPO: &str = "bastianhenneberg/imkr";

/// The release archive to ask for on this machine.
pub fn target_triple() -> Result<&'static str> {
    triple_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// The release archive for `os` on `arch`: static musl binaries for Linux,
/// Apple silicon for macOS.
fn triple_for(os: &str, arch: &str) -> Result<&'static str> {
    Ok(match (os, arch) {
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        (os, arch) => bail!(
            "no release binaries for {os} on {arch}; build from source instead:\n  \
             cargo install --git https://github.com/{REPO} --locked"
        ),
    })
}

/// `v0.1.2` is the tag, `0.1.2` is what `imkr version` prints.
pub fn tag_version(tag: &str) -> &str {
    tag.strip_prefix('v').unwrap_or(tag)
}

/// The `tag_name` of the newest release, out of the API's answer.
pub fn latest_tag_from_json(body: &str) -> Result<String> {
    let value: serde_json::Value =
        serde_json::from_str(body).context("the release API did not answer with JSON")?;
    match value.get("tag_name").and_then(|t| t.as_str()) {
        Some(tag) if !tag.is_empty() => Ok(tag.to_string()),
        // A repository without releases answers 404 with a message, not a tag.
        _ => bail!(
            "no release found: {}",
            value
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("the answer carried no tag_name")
        ),
    }
}

/// The tag of the newest release. First from where
/// `github.com/<repo>/releases/latest` redirects to, which is no API call:
/// the API allows 60 a hour for each address, and every machine here
/// shares one, so a day of releases used them up and `imkr upgrade`
/// stopped. The API stays as the way back, should the redirect
/// ever change.
fn latest_tag() -> Result<String> {
    if downloader()? == "curl"
        && let Ok(out) = Command::new("curl")
            .args(HTTPS_ONLY)
            .args(["-fsSL", "-o", "/dev/null", "-w", "%{url_effective}"])
            .arg(format!("https://github.com/{REPO}/releases/latest"))
            .output()
        && out.status.success()
        && let Some(tag) = tag_from_release_url(&String::from_utf8_lossy(&out.stdout))
    {
        return Ok(tag);
    }
    let body = String::from_utf8_lossy(&fetch(&format!(
        "https://api.github.com/repos/{REPO}/releases/latest"
    ))?)
    .into_owned();
    latest_tag_from_json(&body)
}

/// The tag a release page's address ends in, `…/releases/tag/v1.2.3`.
fn tag_from_release_url(url: &str) -> Option<String> {
    let (_, tag) = url.trim().rsplit_once("/releases/tag/")?;
    let tag = tag.trim_end_matches('/');
    (!tag.is_empty() && !tag.contains(['/', '?', '#', ' '])).then(|| tag.to_owned())
}

/// curl's options that keep a redirect from leaving HTTPS.
const HTTPS_ONLY: [&str; 2] = ["--proto", "=https"];

fn downloader() -> Result<&'static str> {
    for tool in ["curl", "wget"] {
        if Command::new(tool)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(tool);
        }
    }
    bail!("needs curl or wget to download a release")
}

/// The most a download, or what is unpacked from one, may be: it is held in
/// memory. Many times what a release is.
const LARGEST: u64 = 256 << 20;

/// What `url` gives, `LARGEST` at most. curl keeps to https in redirects too;
/// wget, used only where curl is missing, cannot.
pub fn fetch(url: &str) -> Result<Vec<u8>> {
    let tool = downloader()?;
    let mut cmd = Command::new(tool);
    match tool {
        "curl" => cmd.args(HTTPS_ONLY).args(["-fsSL", url]),
        _ => cmd.args(["-qO-", url]),
    };
    let out =
        through(&mut cmd, &[], LARGEST).with_context(|| format!("could not download {url}"))?;
    if !out.status.success() {
        // curl says why (403, 429 for a used-up limit), which spares the
        // guessing a bare address left.
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if why.is_empty() {
            bail!("could not download {url}");
        }
        bail!("could not download {url}: {why}");
    }
    Ok(out.stdout)
}

/// Puts `program` in place of `target`, keeping the old file readable for
/// processes that still have it open: rename inside the same directory is
/// atomic, so no one ever sees a half-written binary.
fn replace_binary(target: &Path, program: &[u8]) -> Result<()> {
    let dir = target
        .parent()
        .ok_or_else(|| anyhow::anyhow!("{} has no directory", target.display()))?;
    let staged = dir.join(format!(
        ".{}.new-{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("imkr"),
        std::process::id()
    ));
    stage(&staged, program)
        .with_context(|| {
            format!(
                "cannot write to {} — install somewhere you own, or re-run with the rights for it",
                dir.display()
            )
        })
        .and_then(|()| Ok(std::fs::rename(&staged, target)?))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&staged);
        })
}

/// Writes `program` to the file `staged`, made here: what lay there, left
/// by an upgrade cut off or a link, goes first and is not written through.
fn stage(staged: &Path, program: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Err(e) = std::fs::remove_file(staged)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e);
    }
    let mut file = crate::platform::new_program(staged)?;
    file.write_all(program)?;
    drop(file);
    crate::platform::runnable_by_all(staged)
}

/// `imkr upgrade`: fetch the newest release and become it, in every
/// running session or only `only`.
pub fn upgrade(only: Option<String>) -> Result<()> {
    let target = target_triple()?;
    let here = env!("CARGO_PKG_VERSION");

    // Where to write has to be settled before anything is replaced: after the
    // rename `/proc/self/exe` points at the unlinked inode and reads back as
    // `… (deleted)`, which is no path to hand anyone.
    let exe = std::env::current_exe()?.canonicalize()?;

    let tag = latest_tag()?;
    let there = tag_version(&tag);

    if there == here {
        println!("imkr {here} is already the latest release");
        println!(
            "{}",
            crate::wabe::installed().line(crate::platform::WABE_SYSTEM)
        );
        // Sessions started before, or left out last time, move over now.
        let _ = crate::cli::update_to(std::env::current_exe()?, only);
        return Ok(());
    }
    println!("imkr {here} -> {there}");

    let archive_name = format!("imkr-{target}.tar.gz");
    let url = format!("https://github.com/{REPO}/releases/download/{tag}/{archive_name}");

    println!("downloading {archive_name}");
    let archive = fetch(&url)?;
    verify_checksum(&archive, &archive_name, &format!("{url}.sha256"))?;
    let program = unpack_imkr(&archive)
        .with_context(|| format!("no imkr out of {archive_name}, nothing was replaced"))?;

    replace_binary(&exe, &program)?;
    println!("replaced {}", exe.display());
    // The new binary says how the Wabe stands, by its own rule: a later
    // imkr may need a later Wabe.
    tell_wabe(&exe);

    // Only worth saying something about if a session is actually running.
    match crate::cli::update_to(exe, only) {
        Ok(()) => {}
        Err(_) => println!("no running session to move over"),
    }
    Ok(())
}

/// Prints the `wabe:` line of `imkr wabe` run by `exe`; nothing from a
/// binary too old to know it.
fn tell_wabe(exe: &Path) {
    let Ok(out) = Command::new(exe)
        .arg("wabe")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return;
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.starts_with("wabe:") {
            println!("{line}");
        }
    }
}

/// Checks `archive` against the checksum file at `url`, which has to name it
/// as `name`.
fn verify_checksum(archive: &[u8], name: &str, url: &str) -> Result<()> {
    // Every release carries one. A missing checksum is a broken or tampered
    // release, not a reason to install without looking.
    let Ok(sums) = fetch(url) else {
        bail!("this release carries no checksum ({url}), nothing was replaced");
    };
    let Some(expected) = sum_of(&String::from_utf8_lossy(&sums), name) else {
        bail!("the checksum at {url} names no {name}, nothing was replaced");
    };
    if sha256(archive)? != expected {
        bail!("checksum does not match, nothing was replaced");
    }
    println!("checksum ok");
    Ok(())
}

/// The sha256 that `sums`, in the format of `sha256sum`, gives the file `name`.
fn sum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(' ')?;
        // A blank before the name for text, a star for binary.
        let file = file.strip_prefix([' ', '*'])?;
        (file == name && is_sha256(sum)).then(|| sum.to_ascii_lowercase())
    })
}

fn is_sha256(sum: &str) -> bool {
    sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The sha256 of `bytes`, in lower case.
fn sha256(bytes: &[u8]) -> Result<String> {
    for tool in [&["sha256sum"][..], &["shasum", "-a", "256"]] {
        // A tool that ran and failed is an answer, not a missing tool.
        if let Ok(out) = through(Command::new(tool[0]).args(&tool[1..]), bytes, LARGEST) {
            let text = String::from_utf8_lossy(&out.stdout);
            return text
                .split_whitespace()
                .next()
                .filter(|sum| out.status.success() && is_sha256(sum))
                .map(str::to_ascii_lowercase)
                .with_context(|| format!("{} gave no checksum, nothing was replaced", tool[0]));
        }
    }
    bail!(NO_SUM_TOOL)
}

/// The program `imkr` out of the release archive `archive`.
fn unpack_imkr(archive: &[u8]) -> Result<Vec<u8>> {
    // release.yml packs a folder, so its name there is `./imkr`.
    for name in ["./imkr", "imkr"] {
        let out = through(
            Command::new("tar").args(["-xzOf", "-", name]),
            archive,
            LARGEST,
        )
        .context("could not unpack it with tar")?;
        // Nothing comes out of a link or a folder of that name.
        if out.status.success() && !out.stdout.is_empty() {
            return Ok(out.stdout);
        }
    }
    bail!("tar found none")
}

/// Runs `command` with `input` on its stdin: how it ended and what it said.
/// One that says more than `most` bytes is ended, and that is an error.
fn through(command: &mut Command, input: &[u8], most: u64) -> std::io::Result<Output> {
    use std::io::{Error, ErrorKind, Read, Write};
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(mut stdin), Some(stdout), Some(stderr)) = pipes else {
        return Err(Error::other("started without its pipes"));
    };
    // All three at once: the pipes are small, and tar writes while it reads.
    std::thread::scope(|scope| {
        // One that stopped reading says why by how it ends.
        scope.spawn(move || stdin.write_all(input));
        let errors = scope.spawn(move || {
            let mut said = Vec::new();
            let _ = stderr.take(64 << 10).read_to_end(&mut said);
            said
        });
        let mut said = Vec::new();
        let read = stdout.take(most + 1).read_to_end(&mut said);
        let too_large = said.len() as u64 > most;
        if too_large || read.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        read?;
        if too_large {
            return Err(Error::new(
                ErrorKind::FileTooLarge,
                format!("too large, more than {} MB", most >> 20),
            ));
        }
        Ok(Output {
            status,
            stdout: said,
            stderr: errors.join().unwrap_or_default(),
        })
    })
}

const NO_SUM_TOOL: &str = "neither sha256sum nor shasum is installed, so the download cannot be \
                           checked; nothing was replaced";

/// Whether the files `sums` names, all beside it, have the sha256 it gives
/// them (the format of `sha256sum`). An error if nothing here can tell.
pub fn sums_match(sums: &Path) -> Result<bool> {
    let dir = sums.parent().context("the checksums lie in no folder")?;
    // Its name alone: a relative path would be looked up from `dir`.
    let file = sums.file_name().context("the checksums have no name")?;
    for tool in [["sha256sum", "-c"], ["shasum", "-c"]] {
        let run = Command::new(tool[0])
            .arg(tool[1])
            .arg(file)
            .current_dir(dir)
            .stdout(std::process::Stdio::null())
            .status();
        // A tool that ran and said no is an answer, not a missing tool.
        if let Ok(status) = run {
            return Ok(status.success());
        }
    }
    bail!(NO_SUM_TOOL)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A redirect to http ends the download as an address does: curl
    /// takes `--proto` for both.
    #[test]
    fn nothing_is_downloaded_without_tls() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let out = Command::new("curl")
            .args(HTTPS_ONLY)
            .args(["-fsSL", "--max-time", "5", &url])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "unsupported protocol");
        assert!(listener.accept().is_err(), "it was asked");
    }

    /// The newest release is read off the redirect, not the rate-limited
    /// API; anything that is not a release page gives no tag.
    #[test]
    fn the_tag_comes_from_the_release_page_address() {
        let url = "https://github.com/bastianhenneberg/imkr/releases/tag/v0.21.141\n";
        assert_eq!(tag_from_release_url(url).as_deref(), Some("v0.21.141"));
        assert_eq!(
            tag_from_release_url("https://github.com/x/y/releases/tag/v1.2.3/").as_deref(),
            Some("v1.2.3")
        );
        assert_eq!(
            tag_from_release_url("https://github.com/x/y/releases"),
            None
        );
        assert_eq!(
            tag_from_release_url("https://github.com/x/y/releases/tag/"),
            None
        );
    }

    #[test]
    fn the_tag_loses_its_v() {
        assert_eq!(tag_version("v0.1.2"), "0.1.2");
        assert_eq!(tag_version("0.1.2"), "0.1.2");
        assert_eq!(tag_version("v1.0.0-rc1"), "1.0.0-rc1");
    }

    #[test]
    fn the_triple_matches_this_machine() {
        let triple = target_triple().unwrap();
        assert!(triple.starts_with(std::env::consts::ARCH));
        let system = if cfg!(target_os = "macos") {
            "-apple-darwin"
        } else {
            "-unknown-linux-musl"
        };
        assert!(triple.ends_with(system), "{triple}");
    }

    #[test]
    fn each_system_gets_its_own_archive() {
        assert_eq!(
            triple_for("linux", "x86_64").unwrap(),
            "x86_64-unknown-linux-musl"
        );
        assert_eq!(
            triple_for("linux", "aarch64").unwrap(),
            "aarch64-unknown-linux-musl"
        );
        assert_eq!(
            triple_for("macos", "aarch64").unwrap(),
            "aarch64-apple-darwin"
        );
        // Intel Macs get none: they build from source.
        let intel = triple_for("macos", "x86_64").unwrap_err().to_string();
        assert!(intel.contains("cargo install"), "{intel}");
    }

    #[test]
    fn the_tag_comes_out_of_the_answer() {
        let tag = latest_tag_from_json(r#"{"tag_name": "v0.2.0", "draft": false}"#).unwrap();
        assert_eq!(tag, "v0.2.0");
    }

    #[test]
    fn a_repository_without_releases_says_so() {
        let err = latest_tag_from_json(r#"{"message": "Not Found"}"#).unwrap_err();
        assert!(err.to_string().contains("Not Found"), "{err}");
        assert!(latest_tag_from_json("<html>").is_err());
    }

    #[test]
    fn a_checksum_counts_only_for_the_file_it_names() {
        let sum = "0123456789abcdef".repeat(4);
        for line in [format!("{sum}  a.tar.gz"), format!("{sum} *a.tar.gz")] {
            assert_eq!(sum_of(&line, "a.tar.gz"), Some(sum.clone()), "{line}");
            assert_eq!(sum_of(&line, "b.tar.gz"), None, "{line}");
        }
        let two = format!("{}  b.tar.gz\n{sum}  a.tar.gz\n", "0".repeat(64));
        assert_eq!(sum_of(&two, "a.tar.gz"), Some(sum.clone()));
        for broken in [
            format!("{}  a.tar.gz", &sum[1..]),
            format!("{}g  a.tar.gz", &sum[1..]),
            sum.clone(),
            format!("{sum} a.tar.gz"),
            String::new(),
        ] {
            assert_eq!(sum_of(&broken, "a.tar.gz"), None, "{broken}");
        }
    }

    #[test]
    fn the_sum_of_bytes_is_their_sha256() {
        assert_eq!(
            sha256(b"program\n").unwrap(),
            "fba13a37a73d657dc0f1e671f0dc714f9891dd4da15ec45bd2a6f83e0434648e"
        );
    }

    /// More than both pipes hold, in and out at once.
    #[test]
    fn a_program_larger_than_a_pipe_goes_through() {
        let large = vec![7; 3 << 20];
        let size = large.len() as u64;
        let out = through(&mut Command::new("cat"), &large, size).unwrap();
        assert!(out.status.success() && out.stdout == large);
        let over = through(&mut Command::new("cat"), &large, size - 1).unwrap_err();
        assert_eq!(over.kind(), std::io::ErrorKind::FileTooLarge, "{over}");
    }

    #[test]
    fn replacing_swaps_the_file_and_leaves_it_runnable() {
        let dir = crate::testdir::root().join(format!("imkr-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("imkr");
        std::fs::write(&target, b"old").unwrap();

        replace_binary(&target, b"new").unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        // Nothing staged is left lying around.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(std::result::Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".imkr"))
            .collect();
        assert!(leftovers.is_empty(), "staged file left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unwritable_directory_says_where_the_problem_is() {
        let missing = Path::new("/this/does/not/exist/imkr");
        let err = replace_binary(missing, b"new").unwrap_err();
        assert!(err.to_string().contains("cannot write to"), "{err}");
    }
}
