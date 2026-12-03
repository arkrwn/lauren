# Development and release process

1. Use main as the release source. Test on the candidate branch and merge it after owner acceptance.
2. Run the [local development gate](DEVELOPMENT.md) with synthetic data. Record the tested commit and platform. Confirm Linux and macOS separately; Linux fixtures do not prove macOS or live chat behavior.
3. Use SemVer. The 0.0.x series is for iteration; v0.1.0 is the first complete candidate for owner acceptance. Do not treat the source version as a published release. Preserve existing tags and releases.
4. Package on each intended native platform: build with `cargo build --release --locked`, then run `sh scripts/package.sh target/release/lauren <archive-name>`. Use the installer's platform and version naming conventions. Generate SHA-256 sums, test installer and archives, and include `LICENSE`, `ATTRIBUTION.md`, and `DEPENDENCY-LICENSES.txt`.
5. Publish only with explicit owner approval after the real-machine check. Publish one immutable release per version. Keep routine work, builds, tests, and releases off GitHub Actions; do not introduce or run workflows unless the owner asks for a specific run.

## Native candidate on macOS

Use the candidate branch or source kit to build the unpublished candidate on an Apple Silicon
or Intel Mac. The native package script runs the installer and archive
fixtures and exercises the extracted binary. See the [macOS test guide](MACOS-TEST.md).

## v0.1.0 publication checklist

- Record the owner’s Slack, Telegram, and WhatsApp acceptance results on the
  candidate. After acceptance, merge the branch and record the exact release
  commit on main.
- Run the local gate at that commit. Use the native package script for each
  OS and architecture you will advertise. Record the Mac model or architecture,
  macOS version, and the Linux distribution and glibc requirement.
- Collect archives named `lauren-v0.1.0-OS-ARCH.tar.gz`, where OS is `macos`
  or `linux` and ARCH is `aarch64` or `x86_64`. Assemble one
  `SHA256SUMS` file with one entry per archive filename. Verify the combined
  file against the exact archives being uploaded.
- Review the locked dependencies and any copied or bundled code for notice
  requirements. Update [ATTRIBUTION.md](../ATTRIBUTION.md) and retain required
  source headers. Verify that each package ships the current notices.
- Confirm the extracted executables report `lauren 0.1.0`, each archive
  contains `LICENSE`, `ATTRIBUTION.md`, and `DEPENDENCY-LICENSES.txt`, and the binaries pass the
  streaming and terminal fixtures. Record the verified platforms and known
  limitations in the release notes.
- After owner approval, tag the tested main commit and attach those archives
  and `SHA256SUMS` to the public release. Verify the published installer on
  each advertised platform.

## Refresh dependency license notices

After changes to `Cargo.lock` or release targets, regenerate the notices from
the locked graph using the checked-in target and license configuration.

```sh
cargo install cargo-about --version 0.9.3 --locked --features cli
out=$(mktemp)
cargo about generate --locked --fail scripts/dependency-notices.hbs > "$out" &&
  python3 -c 'import pathlib, sys; print("\n".join(line.rstrip() for line in pathlib.Path(sys.argv[1]).read_text().splitlines()).rstrip())' "$out" > DEPENDENCY-LICENSES.txt
```

Review the generated changes alongside [ATTRIBUTION.md](../ATTRIBUTION.md).
The generated report covers Cargo crates. Check separately for notices
required by copied code, bundled native sources, or other included assets.
The package fixture compares the archived notice files with the repository.

## Local installation and rollback

For an unpublished build, work from the exact tested commit. Build the binary
and package it locally using the command above. Store the SHA-256 sum alongside
the archive. Verify the archive with `sha256sum -c SHA256SUMS` on Linux or
`shasum -a 256 -c SHA256SUMS` on macOS. Extract into a private staging
directory, run the extracted binary with `--version`, and retain
`LICENSE`, `ATTRIBUTION.md`, and `DEPENDENCY-LICENSES.txt` with the binary.

Before replacing an existing binary, stop the daemon and back up the binary,
settings, encrypted vault, and private state files. Install the new binary in
a separate directory and use that path in your service configuration or shell.
Run `lauren check` and the synthetic trial in a separate settings directory.
To roll back, stop Lauren, restore the previous service binary path and its
matching configuration and state backup, and restart. Protect all copies that
contain credentials, pairing keys, or chat data.
