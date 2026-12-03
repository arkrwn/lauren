# macOS candidate test

Use Terminal on the Mac where you plan to run Lauren. The source kit contains
the unpublished candidate and its fixtures. Find the exact commit in
`SOURCE_REVISION` at the root of the extracted kit.

## Build and verify the native package

1. Check Apple Command Line Tools with `xcode-select -p`. If missing, run
   `xcode-select --install` and finish the installation before continuing.
   You also need Python 3 and [Rustup](https://rustup.rs/). On Apple Silicon,
   use a native Terminal and ARM64 Rust. On Intel, use x86-64 Rust.
2. In the directory containing the downloaded source archive and its checksum,
   run the following.

   ```sh
   shasum -a 256 -c lauren-macos-test-source.tar.gz.sha256
   tar -xzf lauren-macos-test-source.tar.gz
   cd lauren-macos-test
   rustup toolchain install 1.95.0 --profile minimal --component rustfmt --component clippy
   export RUSTUP_TOOLCHAIN=1.95.0
   sh scripts/native-test-package.sh
   ```

   The script prints the paths of the package, checksum and extracted binary.
   It verifies the archive and runs streaming, Ratatui, installer and startup
   fixtures with synthetic data. The package includes the license and
   attribution manifest. Each run creates a new directory under `target/`.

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
