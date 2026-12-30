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
  refuses commands that change who gets in. What it says about other machines (the register) is
  checked when it is merged and again before a line of `authorized_keys` is written; up to
  0.21.227 it was not, and a key with line breaks could add a line without the gate.
- **Pairing machines and people (`imkr hosts pair`, `imkr connect invite`).** Always TLS 1.3; there
  is no plain-text way left and none to fall back to. The certificate is self-signed, and the
  12-character code (60 bits, ten minutes, five tries) proves it: both sides show
  `HMAC-SHA256(K, …)` with `K` from the code by PBKDF2 (600 000 rounds), salted with the TLS
  exporter of the very connection, so a proof is worth nothing on another one. Someone in between
  gets one proof and no code, key or token. Everything after that goes only to the certificate
  proven this way. Labels, contexts and every step: `docs/src/pairing-protocol.md`. Versions up to
  0.21.227 paired in plain HTTP, protected by the VPN alone; contacts from then are cut off until
  both people renew them.
- **`imkr remote` (phone view).** The browser page is plain HTTP and its cookie is a login, so it is
  served only on loopback and VPN addresses (100.64.0.0/10), whatever address was asked for;
  `remote_plain_page = true` lifts that and is warned about at every start. The apps use TLS 1.3 on
  a port of their own, to a self-signed certificate of the machine (`remote-tls.pem`, 0600) whose
  SHA-256 is in the pairing QR code: the app trusts only that certificate and checks the handshake
  signature, so whoever answers in the machine's place gets neither token nor keystroke. Plain HTTP
  from the app goes only to loopback and 100.64.0.0/10, for phones paired before TLS. A phone is
  paired once with a short code; the token is compared in constant time, at most 64 connections are
  served and a request has 20 s to arrive, from the connection to the end of its head.
- **What rests on the VPN.** 100.64.0.0/10 is taken for Tailscale or NetBird. Providers use the same
  range for carrier-grade NAT; imkr cannot tell them apart. In that range ssh takes a new machine's
  host key at the first connection (`accept-new`) unless a pairing brought it.
- **Secrets on the command line.** None: message text and webhook addresses go to child
  processes on stdin, a pairing code is typed when asked for, because argv is readable by every account on the machine.
- **Releases.** `imkr upgrade` and `install.sh` refuse an archive without its `.sha256`
  or without a tool to check it, and curl follows no redirect away from HTTPS (`wget`, used
  where curl is missing, has no such option; the checksum comes from the same place). Plugins and
  catalogs come over HTTPS, ssh or from a local path only.
- **AI Brain** (optional) is reached through the `ai-brain-harness` companion, which
  holds the OAuth token; imkr never sees it.
