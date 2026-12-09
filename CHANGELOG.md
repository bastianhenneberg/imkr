# Changelog

## Unreleased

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
