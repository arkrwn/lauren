mod common;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

fn mode(path: impl AsRef<Path>, bits: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
}

#[test]
fn snapshots_restore_private_state_and_reject_changed_payloads() {
    common::stable_umask();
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
    mode(&source, 0o700);
    mode(&settings, 0o600);
    mode(source.join(".lauren-slack-personal.json"), 0o600);
    mode(&state_dir, 0o700);
    mode(state_dir.join("device.sqlite"), 0o600);
    let keys = source.join("private-notes");
    fs::create_dir(&keys).unwrap();
    fs::write(keys.join("vault.key"), [7u8; 32]).unwrap();
    mode(&keys, 0o700);
    mode(keys.join("vault.key"), 0o600);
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
    // The Notes key comes back private, so Private notes still open.
    let key = destination.join("private-notes/vault.key");
    assert_eq!(fs::read(&key).unwrap(), [7u8; 32]);
    assert_eq!(fs::metadata(&key).unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(
        fs::metadata(destination.join("private-notes"))
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );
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

#[test]
fn bootstrapped_profiles_restore_with_their_assets_and_markdown() {
    common::stable_umask();
    let room = tempfile::tempdir().unwrap();
    let source = room.path().join("fresh");
    let bin = env!("CARGO_BIN_EXE_lauren");
    let command = |args: &[&std::ffi::OsStr]| {
        let output = Command::new(bin).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    command(&["bootstrap".as_ref(), source.as_os_str()]);
    let profile = source.join("profiles/personal");
    let custom_rules = profile.join("alternate-guidance.md");
    let settings = source.join("lauren.toml");
    let toml = fs::read_to_string(&settings).unwrap().replace(
        "profiles/personal/RULES.md",
        "profiles/personal/alternate-guidance.md",
    );
    fs::write(&settings, toml).unwrap();
    fs::write(
        &custom_rules,
        b"Test guidance, not an actual instruction file.",
    )
    .unwrap();
    fs::create_dir(profile.join("knowledge/nested")).unwrap();
    fs::write(profile.join("memory/fixture.md"), b"local note").unwrap();
    fs::write(
        profile.join("knowledge/nested/fixture.markdown"),
        b"fixture corpus",
    )
    .unwrap();
    fs::write(
        profile.join("knowledge/nested/unrelated.txt"),
        b"do not include",
    )
    .unwrap();

    let knowledge = profile.join("knowledge");
    let unsafe_dir = knowledge.join("local-untrusted");
    let unsafe_file = knowledge.join("untrusted.md");
    fs::create_dir(&unsafe_dir).unwrap();
    fs::write(unsafe_dir.join("file.md"), b"not portable").unwrap();
    fs::write(&unsafe_file, b"not portable").unwrap();
    symlink("nested/fixture.markdown", knowledge.join("alias.md")).unwrap();
    mode(&unsafe_dir, 0o770);
    mode(&unsafe_file, 0o620);
    mode(&custom_rules, 0o620);
    let rejected = Command::new(bin)
        .arg("backup")
        .arg(&settings)
        .arg(room.path())
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("trusted regular file"));
    mode(&custom_rules, 0o600);
    mode(settings.as_path(), 0o600);
    mode(knowledge.join("nested"), 0o700);
    mode(knowledge.join("nested/fixture.markdown"), 0o600);
    mode(profile.join("memory/fixture.md"), 0o600);

    let snapshot = PathBuf::from(command(&[
        "backup".as_ref(),
        settings.as_os_str(),
        room.path().as_os_str(),
    ]));
    let restored = PathBuf::from(command(&[
        "restore".as_ref(),
        snapshot.as_os_str(),
        room.path().as_os_str(),
    ]));
    command(&[
        "check".as_ref(),
        "--config".as_ref(),
        restored.join("lauren.toml").as_os_str(),
    ]);
    for asset in [
        "SOUL.md",
        "alternate-guidance.md",
        "README.md",
        "mcp.example.toml",
        "skills/concise-summary.md",
        "memory/fixture.md",
        "knowledge/nested/fixture.markdown",
    ] {
        assert_eq!(
            fs::read(restored.join("profiles/personal").join(asset)).unwrap(),
            fs::read(profile.join(asset)).unwrap(),
            "restored {asset}"
        );
    }
    for untrusted in [
        "nested/unrelated.txt",
        "local-untrusted",
        "untrusted.md",
        "alias.md",
    ] {
        assert!(
            !restored
                .join("profiles/personal/knowledge")
                .join(untrusted)
                .exists()
        );
    }
}
