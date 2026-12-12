mod common;

use std::{fs, process::Command};

#[test]
fn doctor_detects_local_problems_without_disclosing_config_data_or_writing_state() {
    common::stable_umask();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("settings.toml");
    fs::write(
        &config,
        r#"[providers.fixture]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:1"
[profiles.fixture]
provider = "fixture"
model = "fixture"
soul = "private persona"
[profiles.fixture.telegram]
token_env = "LAUREN_TEST_DOCTOR_TOKEN"
allowed_users = [1]
"#,
    )
    .unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_lauren"))
            .args(["doctor", config.to_str().unwrap()])
            .env("LAUREN_TEST_DOCTOR_TOKEN", "101:private_fixture_token")
            // A backtrace names internal symbols such as `__private`, which
            // would trip the disclosure assertion below without a real leak.
            .env("RUST_BACKTRACE", "0")
            .env("RUST_LIB_BACKTRACE", "0")
            .output()
            .unwrap()
    };
    let healthy = run();
    assert!(
        healthy.status.success(),
        "{}",
        String::from_utf8_lossy(&healthy.stderr)
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    fs::write(
        dir.path().join(".lauren-telegram-101.json"),
        b"private corrupt state",
    )
    .unwrap();
    let unhealthy = run();
    assert!(!unhealthy.status.success());
    let output = [unhealthy.stdout, unhealthy.stderr].concat();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("Telegram receipt state"));
    assert!(!output.contains("private"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn doctor_checks_the_notes_keys_that_open_private_notes() {
    use std::os::unix::fs::PermissionsExt;
    common::stable_umask();
    let dir = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let config = dir.path().join("settings.toml");
    fs::write(
        &config,
        r#"[providers.fixture]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:1"
[profiles.fixture]
provider = "fixture"
model = "fixture"
soul = "fixture"
"#,
    )
    .unwrap();
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_lauren"))
            .args(["doctor", config.to_str().unwrap()])
            .env("LAUREN_FILES_ROOT", files.path())
            .env("RUST_BACKTRACE", "0")
            .output()
            .unwrap();
        let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        (out.status.success(), text)
    };
    let sealed = files.path().join("fixture/Private/Ideas");
    fs::create_dir_all(&sealed).unwrap();
    fs::write(sealed.join("plan.md.enc"), b"LRNVLT01").unwrap();
    let (ok, text) = run();
    assert!(!ok, "{text}");
    assert!(text.contains("vault.key is missing"), "{text}");

    let keys = dir.path().join("private-notes");
    fs::create_dir(&keys).unwrap();
    fs::set_permissions(&keys, fs::Permissions::from_mode(0o700)).unwrap();
    let key = keys.join("vault.key");
    fs::write(&key, [1u8; 32]).unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    let (ok, text) = run();
    assert!(!ok, "{text}");
    assert!(
        text.contains("vault.key must be a private 32 byte file"),
        "{text}"
    );

    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let (ok, text) = run();
    assert!(ok, "{text}");
    assert!(text.contains("Notes keys: OK (vault.key)"), "{text}");
    // Doctor only reads; it never prints or changes the key.
    assert_eq!(fs::read(&key).unwrap(), [1u8; 32]);
}
