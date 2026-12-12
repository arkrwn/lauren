mod common;

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::tempdir;

struct Fixture {
    config: PathBuf,
}
impl Fixture {
    fn new(dir: &Path, filename: &str) -> Self {
        let config = dir.join(filename);
        fs::write(
            &config,
            r#"
[providers.local]
protocol = "openai_compatible"
base_url = "http://localhost:12345/v1"
[profiles.alpha]
provider = "local"
model = "fixture"
soul = "fixture"
[profiles.beta]
provider = "local"
model = "fixture"
soul = "fixture"
"#,
        )
        .unwrap();
        Self { config }
    }
    fn run(&self, profile: &str, args: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lauren"))
            .args(["state", profile, "--config"])
            .arg(&self.config)
            .args(args)
            .env("TOKIO_WORKER_THREADS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
    fn ok(&self, args: &[&str], input: &str) -> String {
        let out = self.run("alpha", args, input);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim_end().into()
    }
    fn blocked(&self, args: &[&str]) {
        assert!(!self.run("alpha", args, "").status.success());
    }
    fn find(&self, mode: &str, actor: &str, conversation: &str, query: &str) -> Value {
        serde_json::from_str(&self.ok(&["find", mode, actor, conversation, query], "")).unwrap()
    }
}

const ACTOR: &str = "slack:U1";
const CHAT: &str = "slack:C1:100.001";

#[test]
fn isolated_recall_revision_and_local_recovery() {
    common::stable_umask();
    let d = tempdir().unwrap();
    let f = Fixture::new(d.path(), "lauren.toml");
    let second = Fixture::new(d.path(), "other.toml");
    let note = f.ok(
        &["put", "curated", ACTOR, CHAT, "operator-note-17"],
        "Private fixture plum",
    );
    let q = ["find", "memory", ACTOR, CHAT, "plum"];
    assert!(
        f.find("memory", ACTOR, CHAT, "PLUM private")
            .as_str()
            .unwrap()
            .contains("operator-note-17")
    );
    assert!(f.find("memory", "slack:U2", CHAT, "plum").is_null());
    assert!(
        f.find("memory", ACTOR, "slack:C1:100.002", "plum")
            .is_null()
    );
    assert!(f.find("knowledge", ACTOR, CHAT, "plum").is_null());
    assert!(second.find("memory", ACTOR, CHAT, "plum").is_null());
    assert_eq!(f.run("beta", &q, "").stdout, b"null\n");
    assert!(!f.run("unknown", &q, "").status.success());
    let first = f.ok(
        &["knowledge-put", "guide", ACTOR, CHAT, "manual-1"],
        "retired wording",
    );
    f.ok(
        &["knowledge-put", "guide", ACTOR, CHAT, "manual-2"],
        "replacement phrase",
    );
    assert!(f.find("knowledge", ACTOR, CHAT, "retired").is_null());
    assert!(
        f.find("knowledge", ACTOR, CHAT, "guide phrase")
            .as_str()
            .unwrap()
            .contains("guide v2")
    );
    assert_eq!(
        serde_json::from_str::<Value>(&f.ok(&["inspect", &first], "")).unwrap()["version"],
        1
    );
    let path = d.path().join("snapshot.json");
    let path = path.to_str().unwrap();
    f.ok(&["backup", path], "");
    f.blocked(&["backup", path]);
    assert!(!f.run("beta", &["restore", path], "").status.success());
    f.ok(&["put", "daily", ACTOR, CHAT, "manual-3"], "newer");
    f.ok(&["restore", path], "");
    assert!(f.find("memory", ACTOR, CHAT, "newer").is_null());
    let restored: Value = serde_json::from_str(&f.ok(&["inspect", &note], "")).unwrap();
    assert_eq!(restored["note"]["source"], "operator-note-17");
    let mut broken: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    broken["next_id"] = json!(1);
    fs::write(path, serde_json::to_vec(&broken).unwrap()).unwrap();
    f.blocked(&["restore", path]);
    assert!(!f.find("memory", ACTOR, CHAT, "plum").is_null());
}

#[test]
fn promotion_requires_independent_tests_and_operator_review() {
    common::stable_umask();
    let d = tempdir().unwrap();
    let f = Fixture::new(d.path(), "settings.toml");
    let record = |op: &str, question: &str, answer: Value| {
        f.ok(
            &[op, ACTOR, CHAT, "review-12"],
            &json!({"question":question, "answer":answer}).to_string(),
        )
    };
    let learn = |q: &str| f.find("learned", ACTOR, CHAT, q);
    let evaluate = |p: &str| serde_json::from_str::<Value>(&f.ok(&["evaluate", p], "")).unwrap();

    let e = record("approve-example", "Call sign?", json!("North"));
    let p = f.ok(&["propose", &e], "");
    assert!(learn("Call sign?").is_null());
    f.blocked(&["promote", &p]);
    assert_eq!(evaluate(&p)["cases"], 0);
    f.blocked(&["promote", &p]);
    let positive = record("test-case", "Call  SIGN?", json!("North"));
    f.blocked(&["propose", &positive]);
    assert_eq!(evaluate(&p)["after_passed"], 1);
    record("test-case", "Something unrelated", Value::Null);
    f.blocked(&["promote", &p]); // stale generation
    let trial = evaluate(&p);
    assert_eq!(trial["before_passed"], 1);
    assert_eq!(trial["after_passed"], 2);
    assert!(learn("Call sign?").is_null()); // evaluation was isolated
    f.ok(&["promote", &p], "");
    assert_eq!(learn("call   SIGN?"), "North");
    assert!(learn("call sign").is_null());
    assert!(f.find("learned", "slack:U2", CHAT, "Call sign?").is_null());
    assert!(
        f.find("learned", ACTOR, "slack:C2:1", "Call sign?")
            .is_null()
    );

    let e2 = record("approve-example", "Call sign?", json!("South"));
    let p2 = f.ok(&["propose", &e2], "");
    record("test-case", "call SIGN?", json!("South"));
    assert_eq!(evaluate(&p2)["regressions"], 1);
    f.blocked(&["promote", &p2]);
    assert_eq!(learn("Call sign?"), "North");
    f.ok(&["retire", &positive], "");
    assert_eq!(evaluate(&p2)["regressions"], 0);
    f.ok(&["promote", &p2], "");
    assert_eq!(learn("Call sign?"), "South");
    f.blocked(&["rollback", &p]);
    f.ok(&["rollback", &p2], "");
    assert_eq!(learn("Call sign?"), "North");
    f.ok(&["rollback", &p], "");
    assert!(learn("Call sign?").is_null());

    let wrong = f.run(
        "alpha",
        &["approve-example", ACTOR, CHAT, "label"],
        r#"{"question":"bad", "answer":"x", "permissions":["all"]}"#,
    );
    assert!(!wrong.status.success());
    assert!(
        !String::from_utf8(wrong.stderr)
            .unwrap()
            .contains("permissions")
    );
    assert!(
        !f.run(
            "alpha",
            &["test-case", ACTOR, CHAT, "label"],
            r#"{"question":"bad"}"#
        )
        .status
        .success()
    );
}

#[test]
fn retiring_approval_withdraws_the_answer_from_recall_and_evaluation() {
    common::stable_umask();
    let dir = tempdir().unwrap();
    let f = Fixture::new(dir.path(), "settings.toml");
    let pair = r#"{"question":"Which clock?","answer":"UTC"}"#;
    let approve = || f.ok(&["approve-example", ACTOR, CHAT, "operator-review"], pair);
    let first = approve();
    f.ok(&["test-case", ACTOR, CHAT, "recovery-case"], pair);
    let promote = |example: &str| {
        let proposal = f.ok(&["propose", example], "");
        let trial: Value = serde_json::from_str(&f.ok(&["evaluate", &proposal], "")).unwrap();
        assert_eq!(trial["before_passed"], 0);
        f.ok(&["promote", &proposal], "");
        proposal
    };
    let first_promotion = promote(&first);
    assert_eq!(f.find("learned", ACTOR, CHAT, "Which clock?"), "UTC");
    f.ok(&["retire", &first], "");
    assert!(f.find("learned", ACTOR, CHAT, "Which clock?").is_null());
    f.blocked(&["propose", &first]);
    let backup = dir.path().join("withdrawn.json");
    f.ok(&["backup", backup.to_str().unwrap()], "");
    let second_promotion = promote(&approve());
    f.ok(&["rollback", &second_promotion], "");
    assert!(f.find("learned", ACTOR, CHAT, "Which clock?").is_null());
    f.ok(&["restore", backup.to_str().unwrap()], "");
    assert!(f.find("learned", ACTOR, CHAT, "Which clock?").is_null());
    f.ok(&["rollback", &first_promotion], "");
}

#[test]
fn forgetting_one_memory_preserves_other_records_and_old_backups() {
    common::stable_umask();
    let dir = tempdir().unwrap();
    let f = Fixture::new(dir.path(), "settings.toml");
    let forgotten = f.ok(&["put", "curated", ACTOR, CHAT, "old-note"], "old plum");
    let kept = f.ok(&["put", "curated", ACTOR, CHAT, "new-note"], "new pear");
    let article = f.ok(&["knowledge-put", "guide", ACTOR, CHAT, "handbook"], "pear");
    let before = dir.path().join("before.json");
    let after = dir.path().join("after.json");
    f.ok(&["backup", before.to_str().unwrap()], "");
    f.ok(&["forget", &forgotten], "");
    f.ok(&["backup", after.to_str().unwrap()], "");
    for command in ["inspect", "forget"] {
        f.blocked(&[command, &forgotten]);
    }
    f.blocked(&["forget", &article]);
    assert!(f.find("memory", ACTOR, CHAT, "plum").is_null());
    assert!(!f.find("memory", ACTOR, CHAT, "pear").is_null());
    f.ok(&["inspect", &kept], "");
    f.ok(&["inspect", &article], "");
    f.ok(&["restore", before.to_str().unwrap()], "");
    assert!(!f.find("memory", ACTOR, CHAT, "plum").is_null());
    f.ok(&["restore", after.to_str().unwrap()], "");
    assert!(f.find("memory", ACTOR, CHAT, "plum").is_null());
}
