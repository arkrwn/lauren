# macOS candidate test

Use Terminal on the Mac where you plan to run Lauren. Check Apple Command Line
Tools with `xcode-select -p`. If they are missing, run `xcode-select --install`
and finish the installation. You also need Git, Python 3, and
[Rustup](https://rustup.rs/). On Apple Silicon use a native Terminal and ARM64
Rust. On Intel use x86-64 Rust.

## Build and verify the native package

```sh
git clone --branch v0.1.0-candidate --single-branch https://github.com/arkrwn/lauren.git
cd lauren
git rev-parse HEAD
rustup toolchain install 1.95.0 --profile minimal --component rustfmt --component clippy
export RUSTUP_TOOLCHAIN=1.95.0
sh scripts/native-test-package.sh
```

If you downloaded the source kit, verify it with
`shasum -a 256 -c lauren-macos-test-source.tar.gz.sha256`, extract it, and use
`SOURCE_REVISION` for the commit. Then follow the Rustup and script commands above.

The script prints the package, checksum, and extracted binary paths. It runs
streaming, Ratatui, installer, and startup fixtures with synthetic data. The
package includes the license, attribution manifest, and dependency notices. Each run creates a
new directory under `target/`.

## Run the full development gate

Use the same shell and source directory.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked
cargo build --locked --release --no-default-features --target-dir target/headless
python3 tests/stream_cli.py target/headless/release/lauren
```

For dedicated-account testing, use the absolute path of the extracted binary
in a separate private working directory. Run `lauren setup` to create the test
profiles, then follow the [owner acceptance run](TRIAL.md#v010-owner-acceptance-run).
Record `sw_vers`, `uname -m`, the source revision, package checksum and any
redacted failures. Verify the other architecture separately if you need it.
