//! Shared setup for integration tests.

/// Pin the process umask for fixtures that write settings, vaults and
/// snapshots with default modes. Lauren rejects group-writable private
/// state, so a developer umask such as 0002 (the Debian and Ubuntu default
/// for user-private groups) would otherwise fail these tests even though
/// Lauren's own setup writes explicit modes. Every test in a binary uses the
/// same value, so the process-wide change is idempotent.
pub fn stable_umask() {
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
}
