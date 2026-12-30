# The pairing protocol

How two imkrs that share nothing but a code, read from one screen and typed at the other, get an
encrypted connection to the right one. `imkr hosts pair` / `join` (your own machines,
[machines](machines.md)) and `imkr connect invite` / `join` (other people,
[agents](agents.md#other-peoples-imkrs)) use the same one. The code is in `src/channel.rs`; this page
says what goes over the wire, in the order it does, so that it can be checked without reading it.

The one who shows the code is the *inviter*, the one who types it the *joiner*. The code is typed when
`join` asks for it or read from stdin, never an argument: command lines are readable by every account
on the machine and stay in the shell's history.

## The parts

Nothing here is imkr's own cryptography, only standard parts from
[rustls](https://github.com/rustls/rustls) and
[aws-lc-rs](https://github.com/aws/aws-lc-rs):

| Part | What it is |
|---|---|
| Connection | TLS 1.3 only; no resumption, no server name sent, no client certificate |
| Certificate | self-signed, ECDSA P-256; for machines made for this one pairing and kept in memory only, for contacts the one of `imkr remote` (`remote-tls.pem`) |
| Fingerprint | SHA-256 of the certificate (DER), 64 lowercase hex digits |
| Code | 12 characters of `ABCDEFGHJKLMNPQRSTUVWXYZ23456789` by chance, 60 bits, shown as `ABCD-EFGH-JKLM`; used without dashes, in capitals |
| Channel binding | TLS exporter (RFC 8446 7.5, RFC 5705), 32 bytes, label `EXPERIMENTAL imkr pairing v1`, context `machines` or `contacts` |
| Key | `K = PBKDF2-HMAC-SHA256(password = code, salt = the exporter's 32 bytes, 600 000 rounds, 32 bytes)` |
| Joiner's proof | `HMAC-SHA256(K, "imkr pairing v1 joins")`, 64 hex digits |
| Inviter's proof | `HMAC-SHA256(K, "imkr pairing v1 invites")`, 64 hex digits |

Proofs and codes are compared in constant time.

## Step by step

1. **Connect.** The joiner opens a TLS connection to the address it was given. It does not know the
   certificate yet and takes note of it. The signature of the handshake is checked: whoever answers
   holds that certificate's key.
2. **Bind.** Both ask their end of the TLS connection for the exporter's value and work out `K`. Only
   the two ends of one connection get the same value.
3. **The joiner proves.** `POST /machine/prove` (or `/contact/prove`) with `{"proof": "…"}`. The
   inviter compares. Wrong: `403`, and one of five tries is gone. A body that is no proof counts as
   a wrong one.
4. **The inviter proves.** Right: the answer is `{"proof": "…"}` with the inviter's own. The joiner
   compares, and stops if it is wrong. Until here nothing the other side says is shown, only imkr's
   own words. The certificate from step 1 is now known to be the
   inviter's.
5. **Exchange.** The joiner opens a *second* connection, which it only takes with exactly that
   certificate, signature checked again. `POST /machine/join` carries the code, the machine's name, id,
   account, public ssh key, register and ssh host keys, and the answer the inviter's;
   `POST /contact/join` carries the code, the name, address, certificate fingerprint and a token for
   messages, and the answer the name and token of the other side. The inviter checks the code again.
   A pairing or invitation is used up by it.

Afterwards machines talk over ssh, with the host keys from step 5. Contacts send messages to
`POST /contact/message` with their token, always over TLS and only to the fingerprint they kept.

## What stops whom

- **Someone who listens** sees two TLS 1.3 connections, nothing in them.
- **Someone in between** who answers with a certificate of their own has two connections, one to each
  side, with two different exporter values. The joiner's proof does not fit on the other one, and
  they cannot make one that does. The joiner sent them a proof, no code, no key, no token.
- **Someone who took the proof home** can try codes against it: 2⁶⁰ of them at 600 000 rounds each.
  The code is good for ten minutes and opens nothing afterwards.
- **Someone who guesses** has five tries per code, over both steps together.
- **Someone who copied the certificate** cannot sign the handshake without its key.
- **Someone who reads the code off your screen** and is faster than you gets in. Nothing on the wire
  helps against that; `imkr hosts` and `imkr connect` show who is paired.

The rounds take 0.12 s on a desktop processor with SHA instructions and 0.4 s on the same one without
them (AMD Ryzen 7 5700G); both sides do them once per try. One exchange may take 20 s.
A waiting `hosts pair` answers up to 64 connections at once, 16 of one address, so one that stays
silent keeps nobody out; the codes in them are judged one after the other, as one count.

## Older versions

An imkr up to 0.21.227 paired over plain HTTP. There is no way back to that, on either side:

- The address is shown as `https://…`, which the older `join` refuses before it sends anything.
- If it is typed without `https://`, the older imkr sends its request with the code in plain text. The
  answer is `426 Upgrade Required`, nothing is taken, and if the code was the right one it is void at
  once: whoever listens has read it too.
- A code of 8 characters or an address with `http://` comes from an older imkr: `join` says so and
  sends nothing.
