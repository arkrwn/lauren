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
