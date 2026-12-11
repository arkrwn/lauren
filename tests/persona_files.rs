mod common;

use lauren::config::Config;
use std::{fs, path::Path};

const BASE: &str = r#"
[providers.local]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:1"
[profiles.personal]
provider = "local"
model = "fixture"
"#;

fn write_settings(root: &Path, fields: &str) -> std::path::PathBuf {
    let settings = root.join("lauren.toml");
    fs::write(&settings, format!("{BASE}\n{fields}\n")).unwrap();
    settings
}

#[test]
fn persona_files_take_precedence_and_file_prose_never_serializes() {
    common::stable_umask();
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("persona");
    fs::create_dir(&directory).unwrap();
    fs::write(
        directory.join("SOUL.md"),
        "# File-based persona\nKeep file prose private.\n",
    )
    .unwrap();
    fs::write(directory.join("RULES.md"), "# File-based operating rules\n").unwrap();
    let settings = write_settings(
        root.path(),
        r#"
soul = "previous inline persona"
rules = "previous inline rules"
soul_file = "persona/SOUL.md"
rules_file = "persona/RULES.md"
"#,
    );
    let cfg = Config::load(&settings).unwrap();
    let p = &cfg.profiles["personal"];
    assert!(
        p.effective_soul()
            .unwrap()
            .contains("Keep file prose private.")
    );
    assert!(
        p.effective_rules()
            .unwrap()
            .contains("File-based operating rules")
    );
    let serialized = toml::to_string(&cfg).unwrap();
    assert!(serialized.contains("persona/SOUL.md"));
    assert!(serialized.contains("persona/RULES.md"));
    assert!(serialized.contains("previous inline persona"));
    assert!(serialized.contains("previous inline rules"));
    assert!(!serialized.contains("Keep file prose private."));
    assert!(!serialized.contains("File-based operating rules"));
}

#[test]
fn legacy_inline_and_file_only_both_load() {
    common::stable_umask();
    let root = tempfile::tempdir().unwrap();
    let settings = write_settings(root.path(), "soul = \"legacy inline persona\"");
    let cfg = Config::load(&settings).unwrap();
    assert_eq!(
        cfg.profiles["personal"].effective_soul().unwrap(),
        "legacy inline persona"
    );
    assert_eq!(cfg.profiles["personal"].effective_rules().unwrap(), "");

    fs::write(root.path().join("SOUL.md"), "# Markdown only").unwrap();
    let settings = write_settings(root.path(), "soul_file = \"SOUL.md\"");
    assert_eq!(
        Config::load(&settings).unwrap().profiles["personal"]
            .effective_soul()
            .unwrap(),
        "# Markdown only"
    );
    let cfg: Config = toml::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert!(cfg.profiles["personal"].effective_soul().is_err());
}

#[test]
fn denies_links_escape_invalid_bytes_and_unavailable_files_without_inline_fallback() {
    common::stable_umask();
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("config");
    let local = root.join("persona");
    fs::create_dir_all(&local).unwrap();
    fs::write(fixture.path().join("outside.md"), "outside").unwrap();
    fs::write(local.join("real.md"), "inside").unwrap();
    fs::write(local.join("bytes.md"), [0xff, 0]).unwrap();
    fs::write(local.join("empty.md"), " \t \n").unwrap();
    fs::write(local.join("large.md"), "x".repeat(16_385)).unwrap();
    fs::create_dir(local.join("dir.md")).unwrap();
    std::os::unix::fs::symlink(fixture.path().join("outside.md"), local.join("outside.md"))
        .unwrap();
    std::os::unix::fs::symlink(local.join("real.md"), local.join("link.md")).unwrap();
    std::os::unix::fs::symlink(&local, root.join("alias")).unwrap();
    fs::hard_link(fixture.path().join("outside.md"), local.join("hard.md")).unwrap();
    for bad in [
        "../outside.md",
        "/tmp/SOUL.md",
        "persona/outside.md",
        "persona/link.md",
        "alias/real.md",
        "persona/bytes.md",
        "persona/empty.md",
        "persona/large.md",
        "persona/dir.md",
        "persona/hard.md",
        "persona/missing.md",
        "persona/real.txt",
    ] {
        let settings = write_settings(&root, &format!("soul = \"legacy\"\nsoul_file = {bad:?}"));
        assert!(Config::load(&settings).is_err(), "{bad}");
    }
    let settings = write_settings(&root, "soul = \"legacy\"\nrules_file = \"alias/real.md\"");
    assert!(Config::load(&settings).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn nonblocking_open_rejects_named_pipe_before_reading_any_instructions() {
    common::stable_umask();
    use rustix::fs::{Mode, mkfifoat};

    let root = tempfile::tempdir().unwrap();
    let dir = fs::File::open(root.path()).unwrap();
    mkfifoat(&dir, "SOUL.md", Mode::RUSR | Mode::WUSR).unwrap();
    let settings = write_settings(root.path(), "soul_file = \"SOUL.md\"");
    let error = Config::load(&settings).err().expect("FIFO must not load");
    assert!(format!("{error:#}").contains("regular Markdown file"));
}

#[test]
fn reload_clears_cached_document_after_errors() {
    common::stable_umask();
    let root = tempfile::tempdir().unwrap();
    let soul = root.path().join("SOUL.md");
    fs::write(&soul, "# First").unwrap();
    let settings = write_settings(root.path(), "soul_file = \"SOUL.md\"");
    let mut cfg = Config::load(&settings).unwrap();
    let profile = cfg.profiles.get_mut("personal").unwrap();
    fs::write(&soul, "# Second").unwrap();
    profile.load_persona_files(&settings).unwrap();
    assert_eq!(profile.effective_soul().unwrap(), "# Second");
    fs::remove_file(soul).unwrap();
    assert!(profile.load_persona_files(&settings).is_err());
    assert!(profile.effective_soul().is_err());
}
