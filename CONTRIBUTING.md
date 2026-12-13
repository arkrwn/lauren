# Contributing to Lauren

Thanks for helping. This page is for people. AI agents should also read
[AGENTS.md](AGENTS.md).

## Before you start

- Read [ADR.md](ADR.md). It explains what Lauren is, how it is built, the
  decisions made so far and what is still open.
- For a bigger change, open an issue first so the approach can be agreed
  before you write code.
- Report security problems privately, never in an issue. See
  [SECURITY.md](SECURITY.md).

## Set up

Lauren is one Rust crate (Rust 1.95 or newer) and targets Linux first. The
portal frontend is plain JavaScript, CSS and HTML in `src/portal/`, embedded
in the binary. There is no npm or bundler step.

```sh
sudo apt-get install -y build-essential ca-certificates git python3 nodejs
git clone https://github.com/arkrwn/lauren
cd lauren
cargo build --locked
```

More detail, including browser tests and packaging, is in
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Check your change

Run these before you open a pull request. Run tests as a normal user, not
root, with `umask 077`.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
for f in src/portal/*.js src/portal/app/*.js; do node --check "$f"; done
```

Then run the Python suites listed in `ADR.md` section 3 with
`target/debug/lauren` as the argument. The same checks run on every pull
request.

## Pull requests

- Fork the repository and open the pull request against `main`.
- Keep it to one change, with a clear title and a short description of
  what changed, who it affects and how you tested it.
- Update `ADR.md` in the same pull request when you change behavior or make
  a decision, and add a line to `CHANGELOG.md` under "Unreleased".
- Add or update tests for what you changed.
- Keep the Content Security Policy intact: no inline scripts or inline
  style attributes in markup.
- Do not use em dashes or en dashes in code, docs or messages. Use a comma,
  colon, parentheses or a plain hyphen.
- Leave out lines that credit an AI tool, such as `Co-Authored-By` or
  "Generated with" lines.
- Never commit secrets, real tokens, chat logs or customer data. Use
  synthetic test values.

A passing simulator does not prove that real Slack, Telegram, WhatsApp,
audio, passkey managers or paid providers work. Say in the pull request
which of those you tried for real, if any.

## Code of conduct

Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

## License

By contributing, you agree that your work is licensed under the
[Apache License 2.0](LICENSE), the same license as Lauren.
