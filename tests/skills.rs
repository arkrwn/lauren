mod common;

use lauren::config::Config;
use std::fs;

#[test]
fn loads_only_explicit_profile_skill_files_below_settings_directory() {
    common::stable_umask();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("config");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("research.md"), "Cite sources by title.").unwrap();
    fs::write(dir.path().join("outside.md"), "Private external text.").unwrap();
    std::os::unix::fs::symlink(dir.path().join("outside.md"), root.join("link.md")).unwrap();
    let path = root.join("lauren.toml");
    let config = r#"[providers.local]
protocol = "openai_compatible"
base_url = "http://127.0.0.1:1"
[profiles.alpha]
provider = "local"
model = "fixture"
soul = "alpha"
[profiles.beta]
provider = "local"
model = "fixture"
soul = "beta"
[profiles.alpha.skill_files]
research = "research.md"
"#;
    fs::write(&path, config).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(
        config.profiles["alpha"]
            .skill_instructions()
            .collect::<Vec<_>>(),
        vec![("research", "Cite sources by title.")]
    );
    assert_eq!(config.profiles["beta"].skill_instructions().count(), 0);
    for invalid in ["../outside.md", "link.md"] {
        fs::write(
            &path,
            toml::to_string(&config)
                .unwrap()
                .replace("research.md", invalid),
        )
        .unwrap();
        assert!(Config::load(&path).is_err(), "{invalid}");
    }
}
