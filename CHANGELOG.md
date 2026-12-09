# Changelog

## Unreleased

- `imkr web` is now `imkr remote`: the Android app is native, and the command is named for what
  it does. `imkr remote pair`, `devices`, `forget`, `page`, `state` and `send` as before. `imkr web`
  still works for this release and says on stderr that it is now `imkr remote`; ai-brain-harness
  calls `imkr web page|state|send` and moves to the new name next. The settings keys (`web`,
  `web_listen`), the paired devices and the log (`web.log`) keep their names, nothing to migrate.

## 0.21.151 — 2026-12-09

- Release builds use thin LTO, one codegen unit and no symbols: 13.7 MB to 10.5 MB.
- The sidebar borrows the watcher's session lists instead of copying them per frame
  (17.4 MB to 0.8 MB allocated per build with 180 sessions).
- `git status` for the sidebar runs in a thread: a slow repository no longer holds up input.

## 0.21.150 — 2026-12-09

- Fix: `imkr new --start` with `IMKR_SOCKET` set started its server on the default socket and
  then waited in vain on the given one. The server now listens where the client waits.
- The end-to-end scripts in `tests/` pass again on the current build.

## 0.21.149 — 2026-12-09

- Code structure: `app.rs` is now `src/app/` (one file per theme), `cli.rs` is `src/cli/` (one file
  per command); the longest functions are split into named steps. No change in behaviour.

## 0.21.148 — 2026-12-09

- Code: clippy::pedantic is on; comments carry no ticket numbers, dates or names.
- Sizes that could overflow (web resize, tmux socket, menus) now saturate instead of wrapping.

## 0.21.147 — 2026-12-09

- imkr calls `ai-brain-harness` by its English names (`message`, `notice`, `keepers`, `--from`,
  `--machine` …). This needs ai-brain-harness 0.11.0 or newer.

## 0.21.146 — 2026-12-09

- imkr brings a plain `keeper` skill: `imkr skill keeper --install`, and `imkr skill --install`
  adds it where no keeper skill is yet (one from AI Brain stays). `imkr keeper` names both ways.
- README: AI Brain is an optional integration; without `ai-brain-harness`, imkr never calls it.

## 0.21.145 — 2026-12-09

- First release from the fresh open-source repository: one cleaned commit, private
  data removed, `AGENTS.md`, `SECURITY.md`, `CONTRIBUTING.md` and this changelog added.

## 0.21.144 — 2026-12-09

Security hardening ahead of the open-source release.

- `imkr web`: at most 64 connections at once, 20 s for a whole request head, the device
  token compared in constant time, and a warning when it listens outside loopback and a VPN.
- Contact messages reach `ai-brain-harness` on stdin (needs harness 0.10.0); push
  addresses and bodies reach curl as a config on stdin; logs name only the push host.
- Poisoned locks are recovered instead of panicking in turn, so one failed helper thread
  no longer ends the server.
- The socket directory must be a real directory owned by the user.
- `imkr upgrade` and `install.sh` refuse a release without a checksum.
- Every `unsafe` block is documented; undocumented ones are denied.
- Dependencies updated (all RustSec advisories cleared); cargo-deny and CI on every push.

Earlier versions were released without a changelog.
