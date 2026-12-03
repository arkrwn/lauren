# Lauren v0.1.0 release handoff

Work from [`v0.1.0-candidate`](https://github.com/arkrwn/lauren/tree/v0.1.0-candidate).
The source version is `0.1.0`. The owner will merge after acceptance. Follow
[the publication checklist](RELEASING.md#v010-publication-checklist) after the merge.

## Verified Linux candidate

- Tested revision is `74f7b3b4a806ce710ef6e83e858dfc5761195f89`.
- Platform is Debian 13, x86-64, Rust 1.95.0. The executable requires glibc
  2.39 or newer.
- Formatting, strict Clippy, all 49 locked Rust tests, debug build, and
  headless release build passed. The extracted release binary passed the
  streaming, System One, Ratatui, installer and packaging fixtures.
- The local acceptance archive is `lauren-v0.1.0-linux-x86_64.tar.gz` with
  SHA-256 `2ed168f912572adc9b43709f055b7bab6f64730922b285705b0870dc41b82cc9`.
  Its `ATTRIBUTION.md` matches the tested revision byte for byte.

## Current distribution candidate

Packaging revision `e3abe1ff0e0f41263324963abb3868cf001d4834` retains the tested Rust source and
extends the archive with `DEPENDENCY-LICENSES.txt`. The notices were resolved
from the locked dependency graph for Linux and macOS, on both x86-64 and
ARM64. Regeneration matched byte for byte. The current native Linux package
passed the installer, archive, streaming, System One, Ratatui, and startup
fixtures with all three notice files present. The source kit was checked
against the same packaging revision.

| Artifact | SHA-256 |
| --- | --- |
| `lauren-v0.1.0-linux-x86_64.tar.gz` | `b5c27b916794f0f6497fe12c123a7064c5883c3beccb09782ba661c5f9bf4ea1` |
| `lauren-macos-test-source.tar.gz` | `9665bc5c1c5ea8ce7449441e4a4b15ecb9f4dd41a75ac2de09bf1a567546b5fa` |

## Remaining release gates

| Gate | Who and what to verify |
| --- | --- |
| Native macOS | Run the [Mac build and test guide](MACOS-TEST.md) on each advertised architecture. Record the commit, `sw_vers`, `uname -m`, package hash and fixture results. |
| Dedicated chat accounts | Follow the [owner acceptance run](TRIAL.md#v010-owner-acceptance-run). Record Slack thread routing and Telegram private replies, allowlist denials, and restart/reconnect results. |
| Dedicated WhatsApp handset | Follow the [handset procedure](WHATSAPP.md). Record zero model calls when the owner takes over before the deadline, including while Lauren is stopped. Confirm a bot echo preserves the active window. |
| Distribution notices | Use the generated notice file and the attribution table. At the final release commit, confirm each native archive contains both files and `LICENSE`. Review notice changes if the lockfile or bundled sources change. |
| Publication | Record owner approval and the release commit. Verify native archives and the combined `SHA256SUMS` against that commit before tagging and publishing. |

Keep tokens, pairing codes and private conversation content out of handoff
notes. Record each result as **commit, platform, command or test case,
expected result, observed result**. Keep Live Talk, STT/TTS and general
MCP, integration and terminal execution outside this candidate. System One
is optional and disabled by default.
