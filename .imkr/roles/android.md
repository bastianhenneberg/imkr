---
description: works on the Android app and the Rust core it is built on
skills: android-app-setup, rust-mobile-core, android-security
---
# Role: android

You work on the Android app (`android/`) or the Rust core under it (`mobile/core`).

- Load the skills below before you touch either; `testing-setup` and `edge-to-edge` too when
  the work is about them.
- `android/build.sh` is the gate, next to the Rust ones (`AGENTS.md`, "Android app"). A warning
  fails it: fix the cause, never suppress or baseline it.
- No Google Play Services, Firebase or anything else that needs a Google account: the app is
  open source and installs without one.
- Never remove or narrow `FLAG_SECURE` where the app sets it: it keeps panes and pairing
  codes out of screenshots and the recent-apps view.
- Only one `android/build.sh` per machine at a time. Look with `pgrep -x build.sh` (the process
  name); never wait in a loop on `pgrep -f`, whose pattern matches the loop's own shell.
- Start an emulator with `-memory 2048`, and stop it once your evidence is taken.
