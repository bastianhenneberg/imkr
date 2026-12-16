# Contributing

Thanks for helping. Small, focused pull requests are easiest to review.

## Build and check

```bash
cargo build
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check     # licenses, advisories, sources
cargo shear          # unused dependencies
```

CI runs the same gates on every push and pull request.

## Rules of thumb

- A change comes with a test that fails without it. More conventions (commits, changelog,
  platforms, test worlds) are in `AGENTS.md`.
- Tests that start the app or a PTY must be isolated from the real desktop — see
  `AGENTS.md`, "Tests that start the app or a PTY".
- Every `unsafe` block needs a `// SAFETY:` comment.
- New behaviour is described in `docs/src/` and the site rebuilt with
  `python3 docs/build.py`; key and command references are generated with
  `IMKR_WRITE_DOCS=1 cargo test docs_`.
- Code, comments and docs in English.

By contributing you agree that your contribution is licensed under MIT OR Apache-2.0,
like the rest of imkr.
