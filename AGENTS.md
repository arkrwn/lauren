# Instructions for AI agents

Read `ADR.md` first. It explains what Lauren is, how it is built, the
decisions made so far, what is done and what is still open. Update it in the
same commit when you change behavior or make a decision.

## Rules

- No AI attribution anywhere: no AI `Co-Authored-By` lines, no "Generated
  with" lines, no AI signature in commits, PRs, comments or docs.
- No em dashes or en dashes anywhere. Use a comma, colon, parentheses or a
  plain hyphen.
- Push straight to `main`. Do not open pull requests or leave other branches.
- Never commit secrets or print API keys.
- The portal frontend is plain JS, CSS and HTML in `src/portal/`, embedded in
  the Rust binary. Do not add npm, Vite or another build step.
- Keep the Content Security Policy intact: no inline scripts or style
  attributes in markup.
- Every change updates `ADR.md` (decision or status) and adds a line to
  `CHANGELOG.md` under "Unreleased", so anyone can pick up the work.
- Do not push a tag or create a GitHub Release without the owner's yes.
- Outside contributors work from forks with pull requests, as described in
  `CONTRIBUTING.md`. The push straight to `main` rule is for the
  maintainer and their agents.

## Build and test

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
for f in src/portal/*.js src/portal/app/*.js; do node --check "$f"; done
```

Then run the Python suites listed in `ADR.md` section 3 with
`target/debug/lauren` as the argument. Run tests as a normal user with
`umask 077`. CI (`.github/workflows/ci.yml`) runs the same gate plus
`cargo audit` after every push, but run it locally first.
