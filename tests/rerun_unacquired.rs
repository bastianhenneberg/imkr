//! `.github/scripts/rerun-unacquired.sh` reruns a workflow run only when
//! every failed job of its latest attempt never got a runner, and only up to
//! the third attempt. A real case is rare, so this drives the script with a
//! fake `gh` first on the PATH. The fake answers `gh api` from files and runs
//! the script's own `--jq` filters through `jq`, so the job filter is tested
//! too; `gh run rerun` is only written down.
//!
//! The answers are GitHub's own, fetched read-only: the jobs of release
//! 0.21.194 (attempt 1, its macOS binary cancelled for want of a runner) and
//! of the ci run of 0.21.188 (its `macos` job the same), the annotations of
//! such a job, release 0.21.166 (attempt 1: no runner for the Mac binary and
//! `android` failed on its own, exit code 1) and release 0.21.187, whose
//! `check` failed (exit code 101). One mixed case puts that failed `check`
//! after the 0.21.194 jobs. The no-runner annotations of the three jobs
//! differ only in the commit of their link, so all three answer with those of
//! 0.21.194.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Release 0.21.194 and its Mac binary.
const RUN: u64 = 49_409_588_350;
const MAC_JOB: u64 = 152_082_354_506;
/// The ci run of 0.21.188 and its `macos` job.
const CI_RUN: u64 = 49_268_258_895;
const CI_MAC_JOB: u64 = 151_579_527_933;
/// Release 0.21.166, its Mac binary and its failed `android`.
const MIXED_RUN: u64 = 48_857_263_070;
const MIXED_MAC_JOB: u64 = 150_239_897_229;
const FAILED_ANDROID: u64 = 150_239_896_907;
/// Release 0.21.187 and its failed `check`.
const FAILED_RUN: u64 = 49_254_779_811;
const FAILED_CHECK: u64 = 151_533_566_237;

const FAKE_GH: &str = r#"#!/bin/sh
# Fake gh: "api URL --jq FILTER" answers from $GH_FAKE/<URL with every
# character but letters and digits made "_">, filtered like gh does (jq -r);
# "run rerun ..." is written to $GH_FAKE/reruns. Anything else fails.
echo "$*" >> "$GH_FAKE/calls"
if [ "$1" = api ] && [ "$3" = --jq ] && [ "$#" -eq 4 ]; then
  file="$GH_FAKE/$(printf '%s' "$2" | sed 's/[^A-Za-z0-9]/_/g')"
  [ -f "$file" ] || { echo "fake gh: no answer for $2" >&2; exit 3; }
  exec jq -r "$4" "$file"
fi
if [ "$1" = run ] && [ "$2" = rerun ]; then
  shift 2
  echo "$*" >> "$GH_FAKE/reruns"
  exit 0
fi
echo "fake gh: unexpected call: $*" >&2
exit 3
"#;

fn fixture(name: &str) -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/rerun_unacquired")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// The jobs of release 0.21.194, attempt 1.
fn jobs_0_21_194() -> serde_json::Value {
    fixture("jobs-0.21.194.json")
}

/// The same jobs plus the `check` of 0.21.187 that failed on its own.
fn jobs_mixed() -> serde_json::Value {
    let mut jobs = jobs_0_21_194();
    let failed = fixture("jobs-0.21.187.json")["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|job| job["id"] == FAILED_CHECK)
        .unwrap()
        .clone();
    let list = jobs["jobs"].as_array_mut().unwrap();
    list.push(failed);
    jobs["total_count"] = list.len().into();
    jobs
}

/// One test world: the fake gh and the answers it gives.
struct World {
    dir: PathBuf,
    run: u64,
}

impl World {
    fn new(case: &str, run: u64) -> World {
        let dir = std::env::temp_dir().join(format!(
            "imkr-rerun-unacquired-{}-{case}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let gh = dir.join("bin/gh");
        std::fs::write(&gh, FAKE_GH).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        World { dir, run }
    }

    fn answer(&self, url: &str, body: &serde_json::Value) -> &World {
        let name: String = url
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        std::fs::write(self.dir.join(name), body.to_string()).unwrap();
        self
    }

    /// The run as GitHub shows it now: its latest attempt.
    fn latest(&self, attempt: u32) -> &World {
        self.answer(
            &format!("repos/{{owner}}/{{repo}}/actions/runs/{}", self.run),
            &serde_json::json!({ "id": self.run, "run_attempt": attempt }),
        )
    }

    fn jobs(&self, attempt: u32, jobs: &serde_json::Value) -> &World {
        self.answer(
            &format!(
                "repos/{{owner}}/{{repo}}/actions/runs/{}/attempts/{attempt}/jobs?per_page=100",
                self.run
            ),
            jobs,
        )
    }

    fn annotations(&self, job: u64, annotations: &serde_json::Value) -> &World {
        self.answer(
            &format!("repos/{{owner}}/{{repo}}/check-runs/{job}/annotations"),
            annotations,
        )
    }

    /// Runs the script for `attempt`; returns its output and the reruns it
    /// asked for.
    fn run(&self, attempt: u32) -> (String, String) {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/scripts/rerun-unacquired.sh");
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let jq = Command::new("jq")
            .arg("--version")
            .env("PATH", &path)
            .output();
        assert!(
            jq.is_ok_and(|out| out.status.success()),
            "the fake gh needs jq on the PATH"
        );
        let output = Command::new("bash")
            .arg(&script)
            .arg(self.run.to_string())
            .arg(attempt.to_string())
            .env("PATH", &path)
            .env("GH_FAKE", &self.dir)
            .env("GH_REPO", "example/imkr")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "script failed: {}\nstdout: {stdout}\nstderr: {stderr}",
            output.status
        );
        let reruns = std::fs::read_to_string(self.dir.join("reruns")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&self.dir);
        (stdout, reruns)
    }
}

#[test]
fn a_run_whose_only_failure_got_no_runner_is_rerun() {
    let world = World::new("unacquired", RUN);
    world
        .latest(1)
        .jobs(1, &jobs_0_21_194())
        .annotations(MAC_JOB, &fixture("annotations-unacquired.json"));
    let (out, reruns) = world.run(1);
    assert_eq!(reruns.trim(), format!("{RUN} --failed"), "{out}");
    assert!(
        out.contains("binaries (aarch64-apple-darwin, macos-latest) never got a runner"),
        "{out}"
    );
}

#[test]
fn the_second_attempt_still_gets_a_rerun() {
    let world = World::new("second", RUN);
    world
        .latest(2)
        .jobs(2, &jobs_0_21_194())
        .annotations(MAC_JOB, &fixture("annotations-unacquired.json"));
    let (out, reruns) = world.run(2);
    assert_eq!(reruns.trim(), format!("{RUN} --failed"), "{out}");
}

#[test]
fn the_third_attempt_gets_no_rerun() {
    let world = World::new("third", RUN);
    world
        .latest(3)
        .jobs(3, &jobs_0_21_194())
        .annotations(MAC_JOB, &fixture("annotations-unacquired.json"));
    let (out, reruns) = world.run(3);
    assert_eq!(reruns, "", "{out}");
    assert!(out.contains("attempt 3 of 3, no more reruns"), "{out}");
}

#[test]
fn an_attempt_that_was_rerun_already_gets_no_rerun() {
    // Release 0.21.194 is at attempt 2 by now; an event for attempt 1 is old.
    let world = World::new("overtaken", RUN);
    world
        .latest(2)
        .jobs(1, &jobs_0_21_194())
        .annotations(MAC_JOB, &fixture("annotations-unacquired.json"));
    let (out, reruns) = world.run(1);
    assert_eq!(reruns, "", "{out}");
    assert!(out.contains("no longer the latest (2)"), "{out}");
}

#[test]
fn a_job_that_failed_on_its_own_keeps_the_run_red() {
    // The job that never got a runner comes first: a decision taken on the
    // first failed job alone would rerun.
    let world = World::new("mixed", RUN);
    world
        .latest(1)
        .jobs(1, &jobs_mixed())
        .annotations(MAC_JOB, &fixture("annotations-unacquired.json"))
        .annotations(FAILED_CHECK, &fixture("annotations-exit-101.json"));
    let (out, reruns) = world.run(1);
    assert_eq!(reruns, "", "{out}");
    assert!(
        out.contains("check failed for another reason, no rerun"),
        "{out}"
    );
}

#[test]
fn a_failed_job_without_annotations_gets_no_rerun() {
    let world = World::new("bare", RUN);
    world
        .latest(1)
        .jobs(1, &jobs_0_21_194())
        .annotations(MAC_JOB, &serde_json::json!([]));
    let (out, reruns) = world.run(1);
    assert_eq!(reruns, "", "{out}");
    assert!(out.contains("failed for another reason"), "{out}");
}

#[test]
fn a_release_that_failed_its_checks_gets_no_rerun() {
    // Release 0.21.187 as it was: check failed, everything after it skipped.
    let world = World::new("failed", FAILED_RUN);
    world
        .latest(1)
        .jobs(1, &fixture("jobs-0.21.187.json"))
        .annotations(FAILED_CHECK, &fixture("annotations-exit-101.json"));
    let (out, reruns) = world.run(1);
    assert_eq!(reruns, "", "{out}");
    assert!(
        out.contains("check failed for another reason, no rerun"),
        "{out}"
    );
}

#[test]
fn a_ci_run_whose_macos_job_got_no_runner_is_rerun() {
    let world = World::new("ci", CI_RUN);
    world
        .latest(1)
        .jobs(1, &fixture("jobs-ci-0.21.188.json"))
        .annotations(CI_MAC_JOB, &fixture("annotations-unacquired.json"));
    let (out, reruns) = world.run(1);
    assert_eq!(reruns.trim(), format!("{CI_RUN} --failed"), "{out}");
    assert!(out.contains("macos never got a runner"), "{out}");
}

#[test]
fn a_release_with_no_runner_and_a_failed_build_gets_no_rerun() {
    // Release 0.21.166, attempt 1, as GitHub lists it: android first.
    let world = World::new("mixed-real", MIXED_RUN);
    world
        .latest(1)
        .jobs(1, &fixture("jobs-0.21.166.json"))
        .annotations(FAILED_ANDROID, &fixture("annotations-exit-1.json"))
        .annotations(MIXED_MAC_JOB, &fixture("annotations-unacquired.json"));
    let (out, reruns) = world.run(1);
    assert_eq!(reruns, "", "{out}");
    assert!(
        out.contains("android failed for another reason, no rerun"),
        "{out}"
    );
}
