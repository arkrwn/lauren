use std::{fs, path::PathBuf, process::Command};

#[test]
fn snapshots_restore_private_state_and_reject_changed_payloads() {
    let room = tempfile::tempdir().unwrap();
    let source = room.path().join("config");
    fs::create_dir(&source).unwrap();
    let settings = source.join("lauren.toml");
    fs::write(&settings, include_str!("../lauren.example.toml")).unwrap();
    fs::write(source.join(".lauren-slack-personal.json"), b"{}").unwrap();
    fs::write(source.join(".env"), b"never copy").unwrap();
    let state_dir = source.join(".lauren-whatsapp-personal-fixture");
    fs::create_dir(&state_dir).unwrap();
    let unlock = state_dir.join("unlock");
    fs::write(&unlock, b"vault password").unwrap();
    fs::write(state_dir.join("device.sqlite"), b"test local state").unwrap();
    let bin = env!("CARGO_BIN_EXE_lauren");
    let backup = Command::new(bin)
        .arg("backup")
        .arg(&settings)
        .arg(room.path())
        .env("LAUREN_VAULT_PASSWORD_FILE", &unlock)
        .output()
        .unwrap();
    assert!(
        backup.status.success(),
        "{}",
        String::from_utf8_lossy(&backup.stderr)
    );
    let snapshot = PathBuf::from(String::from_utf8(backup.stdout).unwrap().trim());
    let restore = || {
        Command::new(bin)
            .arg("restore")
            .arg(&snapshot)
            .arg(room.path())
            .output()
            .unwrap()
    };
    let restored = restore();
    assert!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stderr)
    );
    let destination = PathBuf::from(String::from_utf8(restored.stdout).unwrap().trim());
    assert_eq!(
        fs::read(destination.join("lauren.toml")).unwrap(),
        fs::read(settings).unwrap()
    );
    assert_eq!(
        fs::read(destination.join(".lauren-slack-personal.json")).unwrap(),
        b"{}"
    );
    assert!(!destination.join(".env").exists());
    let restored_device = destination.join(".lauren-whatsapp-personal-fixture");
    assert_eq!(
        fs::read(restored_device.join("device.sqlite")).unwrap(),
        b"test local state"
    );
    assert!(!restored_device.join("unlock").exists());
    fs::write(
        snapshot.join("files/.lauren-slack-personal.json"),
        b"tampered",
    )
    .unwrap();
    assert!(!restore().status.success());
}
