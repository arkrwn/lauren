use super::{Access, Endpoint, Policy, Store};
use std::cell::Cell;

struct Rules {
    destination_manager_active: Cell<bool>,
}

impl Policy for Rules {
    fn peer_allowed(&self, profile: &str, peer: &str) -> bool {
        matches!((profile, peer), ("home", "work") | ("work", "home"))
    }

    fn access(&self, endpoint: &Endpoint) -> Access {
        match (endpoint.profile.as_str(), endpoint.actor.as_str()) {
            ("home", "telegram:1") | ("work", "slack:U1") => Access::Member,
            ("home", "telegram:2") => Access::Manager,
            ("work", "slack:U2") if self.destination_manager_active.get() => Access::Manager,
            _ => Access::Denied,
        }
    }
}

fn endpoint(profile: &str, actor: &str) -> Endpoint {
    Endpoint {
        profile: profile.to_owned(),
        actor: actor.to_owned(),
    }
}

#[test]
fn both_profiles_must_authorize_before_the_exact_recipient_can_take_once() {
    let state = tempfile::tempdir().unwrap();
    let rules = Rules {
        destination_manager_active: Cell::new(true),
    };
    let source = endpoint("home", "telegram:1");
    let target = endpoint("work", "slack:U1");
    let home_manager = endpoint("home", "telegram:2");
    let work_manager = endpoint("work", "slack:U2");
    let mut handoff = Store::open(state.path()).unwrap();
    let id = handoff
        .request(&rules, &source, &target, "review the fixture", 100)
        .unwrap();
    assert_eq!(handoff.pending(&rules, &home_manager, 100).len(), 1);
    assert!(handoff.statuses(&rules, "unrelated", 100).is_empty());
    let metadata = handoff.statuses(&rules, "home", 100);
    assert_eq!(metadata, handoff.statuses(&rules, "work", 100));
    assert_eq!(
        metadata,
        vec![serde_json::json!({
            "id": id, "source": "home", "target": "work",
            "state": "awaiting source manager",
        })]
    );
    assert!(handoff.take(&rules, &target, id, 100).is_err());
    assert!(handoff.review(&rules, &source, id, true, 100).is_err());
    assert!(handoff.pending(&rules, &work_manager, 100).is_empty());
    assert!(
        handoff
            .review(&rules, &work_manager, id, true, 100)
            .is_err()
    );
    handoff
        .review(&rules, &home_manager, id, true, 100)
        .unwrap();
    assert!(handoff.take(&rules, &target, id, 100).is_err());
    handoff
        .review(&rules, &work_manager, id, true, 100)
        .unwrap();
    assert!(handoff.take(&rules, &work_manager, id, 100).is_err());
    drop(handoff);

    let mut handoff = Store::open(state.path()).unwrap();
    assert_eq!(handoff.mailbox(&rules, &target, 100).len(), 1);
    rules.destination_manager_active.set(false);
    assert!(handoff.take(&rules, &target, id, 100).is_err());
    rules.destination_manager_active.set(true);
    assert_eq!(
        handoff.take(&rules, &target, id, 100).unwrap().payload,
        "review the fixture"
    );
    drop(handoff);

    let mut handoff = Store::open(state.path()).unwrap();
    assert!(handoff.take(&rules, &target, id, 100).is_err());
    let reply = handoff
        .request(&rules, &target, &source, "done", 101)
        .unwrap();
    handoff
        .review(&rules, &work_manager, reply, true, 101)
        .unwrap();
    handoff
        .review(&rules, &home_manager, reply, true, 101)
        .unwrap();
    assert_eq!(
        handoff.take(&rules, &source, reply, 101).unwrap().payload,
        "done"
    );
}

#[test]
fn rejection_expiration_and_unapproved_peers_do_not_release_content() {
    let dir = tempfile::tempdir().unwrap();
    let rules = Rules {
        destination_manager_active: Cell::new(true),
    };
    let a = endpoint("home", "telegram:1");
    let b = endpoint("work", "slack:U1");
    let am = endpoint("home", "telegram:2");
    let bm = endpoint("work", "slack:U2");
    let mut store = Store::open(dir.path()).unwrap();
    assert!(store.request(&rules, &a, &a, "no", 1).is_err());
    let id = store.request(&rules, &a, &b, "reject", 1).unwrap();
    store.review(&rules, &am, id, true, 1).unwrap();
    store.review(&rules, &bm, id, false, 1).unwrap();
    assert!(store.review(&rules, &am, id, true, 1).is_err());
    assert!(store.mailbox(&rules, &b, 1).is_empty());

    let id = store.request(&rules, &a, &b, "expire", 2).unwrap();
    store.review(&rules, &am, id, true, 2).unwrap();
    store.review(&rules, &bm, id, true, 2).unwrap();
    assert!(store.take(&rules, &b, id, 1).is_err());
    assert!(store.take(&rules, &b, id, 3602).is_err());
}

#[test]
fn repository_rejects_busy_and_public_state_and_never_reuses_consumed_ids() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let rules = Rules {
        destination_manager_active: Cell::new(true),
    };
    let a = endpoint("home", "telegram:1");
    let b = endpoint("work", "slack:U1");
    let am = endpoint("home", "telegram:2");
    let mut store = Store::open(dir.path()).unwrap();
    assert!(Store::open(dir.path()).is_err());
    let id = store.request(&rules, &a, &b, "one", 1).unwrap();
    assert!(store.request(&rules, &a, &b, &"x".repeat(2049), 1).is_err());
    assert!(store.request(&rules, &a, &b, "one\ntwo", 1).is_err());
    store.review(&rules, &am, id, false, 1).unwrap();
    drop(store);

    let mut store = Store::open(dir.path()).unwrap();
    let next = store.request(&rules, &a, &b, "two", 2).unwrap();
    assert!(next > id);
    drop(store);

    let path = dir.path().join(".lauren-handoffs/inbox.json");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Store::open(dir.path()).is_err());
}

#[test]
fn dm_commands_handle_review_and_delivery_without_enabling_shared_chat() {
    let dir = tempfile::tempdir().unwrap();
    let rules = Rules {
        destination_manager_active: Cell::new(true),
    };
    let a = endpoint("home", "telegram:1");
    let b = endpoint("work", "slack:U1");
    let am = endpoint("home", "telegram:2");
    let bm = endpoint("work", "slack:U2");
    let cmd = |actor: &Endpoint, private, input: &str| {
        crate::handoff_commands::dispatch(dir.path(), &rules, actor, private, input, 100)
    };
    let reply = |actor: &Endpoint, input: &str| match cmd(actor, true, input).unwrap() {
        crate::handoff_commands::Dispatch::Reply(text) => text,
        crate::handoff_commands::Dispatch::Run(_) => panic!("chat reply expected"),
    };
    let request = "/handoff request work slack:U1 Check <@U9> & verify";
    assert!(crate::handoff_commands::recognizes(request));
    assert!(!crate::handoff_commands::recognizes("/handoff-other"));
    assert!(cmd(&a, false, request).is_err());
    assert!(!dir.path().join(".lauren-handoffs").exists());
    assert!(reply(&a, request).contains("#1"));
    assert!(cmd(&bm, true, "/handoff inspect 1").is_err());
    assert!(reply(&am, "/handoff inspect 1").contains("Check <@U9> & verify"));
    cmd(&am, true, "/handoff approve 1").unwrap();
    assert!(reply(&bm, "/handoff inspect 1").contains("Check &lt;@U9&gt; &amp; verify"));
    cmd(&bm, true, "/handoff approve 1").unwrap();
    assert!(cmd(&b, false, "/handoff take 1").is_err());
    assert!(reply(&b, "/handoff take 1").contains("Check &lt;@U9&gt; &amp; verify"));
    assert!(cmd(&b, true, "/handoff take 1").is_err());
    assert!(cmd(&b, true, "/handoff run 1").is_err());

    assert!(reply(&a, request).contains("#2"));
    assert!(cmd(&b, true, "/handoff run 2").is_err());
    cmd(&am, true, "/handoff approve 2").unwrap();
    assert!(cmd(&b, true, "/handoff run 2").is_err());
    cmd(&bm, true, "/handoff approve 2").unwrap();
    assert!(cmd(&bm, true, "/handoff run 2").is_err());
    assert!(cmd(&b, false, "/handoff run 2").is_err());
    match cmd(&b, true, "/handoff run 2").unwrap() {
        crate::handoff_commands::Dispatch::Run(item) => {
            assert_eq!(item.payload, "Check <@U9> & verify");
        }
        crate::handoff_commands::Dispatch::Reply(_) => panic!("model turn expected"),
    }
    assert!(cmd(&b, true, "/handoff run 2").is_err());
    assert!(cmd(&b, true, "/handoff take 2").is_err());
}

#[test]
fn config_policy_checks_both_transport_allowlists_and_explicit_manager_role() {
    let cfg: lauren::config::Config = toml::from_str(
        r#"
        [providers.fixture]
        protocol = "openai_compatible"
        base_url = "http://127.0.0.1:9001/v1"
        [profiles.home]
        provider = "fixture"
        model = "fixture"
        soul = "fixture"
        handoff_peers = ["work"]
        [profiles.home.telegram]
        token_env = "TELEGRAM_TEST"
        allowed_users = [1, 2]
        [profiles.home.permissions]
        managers = ["telegram:2", "telegram:3"]
        [profiles.work]
        provider = "fixture"
        model = "fixture"
        soul = "fixture"
        handoff_peers = ["home"]
        [profiles.work.slack]
        app_token_env = "SLACK_APP_TEST"
        bot_token_env = "SLACK_BOT_TEST"
        allowed_users = ["U1", "U2"]
        [profiles.work.permissions]
        managers = ["slack:U2"]
        "#,
    )
    .unwrap();
    assert!(cfg.peer_allowed("home", "work"));
    assert!(cfg.peer_allowed("work", "home"));
    assert!(!cfg.peer_allowed("home", "home"));
    assert!(cfg.access(&endpoint("home", "telegram:1")) == Access::Member);
    assert!(cfg.access(&endpoint("home", "telegram:2")) == Access::Manager);
    assert!(cfg.access(&endpoint("home", "telegram:02")) == Access::Denied);
    assert!(cfg.access(&endpoint("home", "telegram:3")) == Access::Denied);
    assert!(cfg.access(&endpoint("home", "slack:U2")) == Access::Denied);
    assert!(cfg.access(&endpoint("work", "slack:U2")) == Access::Manager);
}
