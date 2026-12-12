mod common;

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn serve_turn(
    mut stream: TcpStream,
    expected_model: &str,
    expected_key: &str,
    expected: &[&str],
) -> Value {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut input = BufReader::new(&mut stream);
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    assert!(line.starts_with("POST /v1/chat/completions "));
    let (mut size, mut auth) = (None, None);
    loop {
        line.clear();
        input.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => size = Some(value.trim().parse::<usize>().unwrap()),
            "authorization" => auth = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    let mut body = vec![0; size.unwrap()];
    input.read_exact(&mut body).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(auth.as_deref(), Some(expected_key));
    assert_eq!(body["model"], expected_model);
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    if !expected.is_empty() {
        assert_eq!(
            messages[1..]
                .iter()
                .map(|m| m["content"].as_str().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
    let reply = json!({"choices":[{"message":{"content":"hello\u{1b}[31m"}}]}).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.len(), reply,
    ).unwrap();
    body
}

#[test]
fn saved_chat_is_terminal_only_and_switches_keys_without_switching_history() {
    common::stable_umask();
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = listener.local_addr().unwrap();
    let config = format!(
        r#"
[providers.loopback]
protocol = "openai_compatible"
base_url = "http://{origin}/v1"
[profiles.personal]
provider = "loopback"
model = "model-alpha"
soul = "personal instructions"
api_key_env = "LAUREN_FIXTURE_ALPHA"
[profiles.work]
provider = "loopback"
model = "model-work"
soul = "work instructions"
api_key_env = "LAUREN_FIXTURE_BETA"
"#
    );
    let settings = dir.path().join("lauren.toml");
    fs::write(&settings, &config).unwrap();
    let server = thread::spawn(move || {
        for (model, key, expected) in [
            ("model-alpha", "Bearer fake-alpha", vec!["alpha one"]),
            (
                "model-alpha",
                "Bearer fake-alpha",
                vec!["alpha one", "hello[31m", "alpha two"],
            ),
            ("model-alpha", "Bearer fake-alpha", vec!["alpha reset"]),
            ("model-work", "Bearer fake-beta", vec!["work one"]),
        ] {
            let deadline = Instant::now() + Duration::from_secs(6);
            let conn = loop {
                match listener.accept() {
                    Ok((conn, _)) => break conn,
                    Err(err)
                        if err.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(err) => panic!("expected a provider request: {err}"),
                }
            };
            serve_turn(conn, model, key, &expected);
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_lauren"))
        .arg("chat")
        .current_dir(dir.path())
        .env("LAUREN_HOME", dir.path())
        .env("LAUREN_FIXTURE_ALPHA", "fake-alpha")
        .env("LAUREN_FIXTURE_BETA", "fake-beta")
        .env("NO_PROXY", "127.0.0.1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"alpha one\nalpha two\n/new\nalpha reset\n/profile work\nwork one\n/quit\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    server.join().unwrap();
    let visible = String::from_utf8(output.stdout).unwrap();
    assert!(!visible.contains('\u{1b}'));
    assert!(!visible.contains("fake-alpha") && !visible.contains("fake-beta"));
    assert_eq!(visible.matches("hello[31m").count(), 4, "{visible}");
    assert_eq!(fs::read_to_string(settings).unwrap(), config);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn quick_help_and_explicit_missing_config_never_fall_back_to_a_secret_prompt() {
    common::stable_umask();
    let dir = tempfile::tempdir().unwrap();
    let binary = env!("CARGO_BIN_EXE_lauren");
    let help = Command::new(binary)
        .args(["chat", "--help"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--quick"));
    let invalid = Command::new(binary)
        .args(["chat", "--config", "missing.toml"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("OpenRouter API key"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

fn local_cmd(root: &Path, args: &[&str], turns: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lauren"))
        .args(args)
        .current_dir(root)
        .env("LAUREN_HOME", root)
        .env("LAUREN_FIXTURE_KEY", "fake-context-key")
        .env("NO_PROXY", "127.0.0.1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(turns.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn fresh_profile_chat_reads_markdown_and_durable_notes_after_restart_without_crossing_profiles() {
    common::stable_umask();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("home");
    local_cmd(&root, &["bootstrap", home.to_str().unwrap()], "");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = listener.local_addr().unwrap();
    fs::write(
        home.join("lauren.toml"),
        format!(
            r#"
[providers.fixture]
protocol = "openai_compatible"
base_url = "http://{origin}/v1"
[profiles.personal]
provider = "fixture"
model = "personal"
soul = "personal instructions"
api_key_env = "LAUREN_FIXTURE_KEY"
[profiles.work]
provider = "fixture"
model = "work"
soul = "work instructions"
api_key_env = "LAUREN_FIXTURE_KEY"
"#
        ),
    )
    .unwrap();
    local_cmd(&home, &["bootstrap"], "");
    assert!(home.join("profiles/work/skills").is_dir());
    let base = home.join("profiles/personal");
    fs::create_dir(base.join("knowledge/ops")).unwrap();
    fs::write(
        base.join("knowledge/ops/note.md"),
        "Nebula uses Asia/Jakarta.",
    )
    .unwrap();
    fs::write(
        base.join("memory/prefs.md"),
        "Nebula status reports use Bahasa Indonesia.",
    )
    .unwrap();
    fs::write(
        home.join("profiles/work/knowledge/work.md"),
        "Nebula work-only 58192.",
    )
    .unwrap();
    // Match the private document contract regardless of the caller's umask.
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        base.join("knowledge/ops"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    for file in [
        base.join("knowledge/ops/note.md"),
        base.join("memory/prefs.md"),
        home.join("profiles/work/knowledge/work.md"),
    ] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let writable = base.join("knowledge/untrusted.md");
    fs::write(
        &writable,
        "Nebula Jakarta Bahasa group writable fixture 86420.",
    )
    .unwrap();
    fs::set_permissions(&writable, fs::Permissions::from_mode(0o660)).unwrap();
    let outside = root.join("outside.md");
    fs::write(&outside, "Nebula symlink-only 71360.").unwrap();
    std::os::unix::fs::symlink(&outside, base.join("knowledge/link.md")).unwrap();
    assert!(
        local_cmd(
            &home,
            &["chat"],
            "/remember Nebula has revision 73014.\n/quit\n"
        )
        .contains("Saved memory #1")
    );
    assert!(
        local_cmd(
            &home,
            &[
                "state",
                "personal",
                "knowledge-put",
                "nebula",
                "local-owner",
                "terminal",
                "fixture"
            ],
            "Nebula obsolete revision 31756."
        )
        .contains('2')
    );
    local_cmd(
        &home,
        &[
            "state",
            "personal",
            "knowledge-put",
            "nebula",
            "local-owner",
            "terminal",
            "fixture",
        ],
        "Nebula active revision 43021.",
    );
    local_cmd(
        &home,
        &[
            "state",
            "personal",
            "put",
            "curated",
            "someone-else",
            "elsewhere",
            "fixture",
        ],
        "Nebula other audience only 61503.",
    );
    let server = thread::spawn(move || {
        for (model, required, forbidden) in [
            (
                "personal",
                vec!["Asia/Jakarta", "Bahasa Indonesia", "73014"],
                vec!["58192", "71360", "61503", "86420"],
            ),
            (
                "personal",
                vec!["43021"],
                vec!["31756", "61503", "58192", "71360"],
            ),
            (
                "work",
                vec!["58192"],
                vec![
                    "73014",
                    "Asia/Jakarta",
                    "Bahasa Indonesia",
                    "71360",
                    "61503",
                ],
            ),
            (
                "personal",
                vec!["What about Nebula?"],
                vec!["73014", "Asia/Jakarta", "Bahasa Indonesia", "43021"],
            ),
        ] {
            let deadline = Instant::now() + Duration::from_secs(10);
            let conn = loop {
                match listener.accept() {
                    Ok((conn, _)) => break conn,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("expected provider request: {e}"),
                }
            };
            let body = serve_turn(conn, model, "Bearer fake-context-key", &[]);
            let system = body["messages"][0]["content"].as_str().unwrap();
            let turn = body["messages"][1]["content"].as_str().unwrap();
            assert!(!system.contains("reference excerpts"));
            for fragment in required {
                assert!(turn.contains(fragment), "missing {fragment}: {turn}");
            }
            for fragment in forbidden {
                assert!(!turn.contains(fragment), "unexpected {fragment}: {turn}");
            }
        }
    });
    assert!(
        local_cmd(&home, &["chat"], "Nebula Jakarta Bahasa 73014\n/quit\n").contains("Lauren:")
    );
    assert!(local_cmd(&home, &["chat"], "Nebula active revision\n/quit\n").contains("Lauren:"));
    assert!(local_cmd(&home, &["chat", "work"], "What about Nebula?\n/quit\n").contains("Lauren:"));
    assert!(
        local_cmd(
            &home,
            &["chat", "--no-context"],
            "What about Nebula?\n/quit\n"
        )
        .contains("Lauren:")
    );
    server.join().unwrap();
}

#[test]
fn shows_configured_model_reset_alias_and_redacted_provider_status() {
    common::stable_umask();
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = listener.local_addr().unwrap();
    fs::write(
        home.join("lauren.toml"),
        format!(
            r#"
[providers.fixture]
protocol = "openai_compatible"
base_url = "http://{origin}/v1"
[profiles.personal]
provider = "fixture"
model = "fixture-model"
soul = "fixture"
api_key_env = "LAUREN_FIXTURE_KEY"
"#
        ),
    )
    .unwrap();
    let peer = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        let mut size = 0;
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                size = value.trim().parse().unwrap();
            }
        }
        reader.read_exact(&mut vec![0; size]).unwrap();
        let body = "DO-NOT-PRINT-PROVIDER-BODY";
        write!(stream, "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let output = local_cmd(&home, &["chat"], "/model\n/reset\nTest\n/quit\n");
    peer.join().unwrap();
    assert!(
        output.contains("Configured model: fixture-model (fixture)"),
        "{output}"
    );
    assert!(output.contains("Started a new local chat."), "{output}");
    assert!(
        output.contains("HTTP 429") && !output.contains("DO-NOT-PRINT-PROVIDER-BODY"),
        "{output}"
    );
}
