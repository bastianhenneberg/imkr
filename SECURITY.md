# Security

## Reporting a vulnerability

Please report vulnerabilities privately through
[GitHub Security Advisories](https://github.com/bastianhenneberg/imkr/security/advisories/new),
not in a public issue. You get an answer within a week. Fixes ship in the next release;
only the latest release is supported.

## What imkr trusts, and what it does not

- **The local socket.** The server listens on a Unix socket in `$XDG_RUNTIME_DIR/imkr`
  (or `/tmp/imkr-<uid>`, which must be a real directory owned by you, mode 0700).
  Anyone who can open it controls your panes — it is protected by file permissions only.
- **Other machines (`imkr hosts`).** A paired machine reaches this one over ssh with a key
  that is pinned in `authorized_keys` to `imkr gate`. The gate rebuilds the command it was
  asked to run and runs it only if imkr itself would have written exactly that line, and it
  refuses commands that change who gets in.
- **`imkr remote` (phone view).** Plain HTTP. Listen only on loopback or a VPN address
  (Tailscale/NetBird); imkr warns when it listens anywhere else, because the device cookie
  is a login. A phone is paired once with a short code; the token is compared in constant
  time, at most 64 connections are served and a request head has 20 s to arrive.
- **Secrets on the command line.** None: message text and webhook addresses go to child
  processes on stdin, because argv is readable by every account on the machine.
- **Releases.** `imkr upgrade` and `install.sh` refuse an archive without its `.sha256`
  or without a tool to check it.
- **AI Brain** (optional) is reached through the `ai-brain-harness` companion, which
  holds the OAuth token; imkr never sees it.
