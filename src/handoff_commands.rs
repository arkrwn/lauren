//! Authenticated, private chat entry point for manager-reviewed handoffs.
use crate::handoff::{Access, Endpoint, Policy, Store};
use anyhow::{Context, Result, bail, ensure};
use lauren::config::Config;
use std::path::Path;

impl Policy for Config {
    fn peer_allowed(&self, profile: &str, peer: &str) -> bool {
        self.profiles
            .get(profile)
            .is_some_and(|entry| entry.handoff_peers.contains(peer))
    }

    fn access(&self, endpoint: &Endpoint) -> Access {
        let Some(profile) = self.profiles.get(&endpoint.profile) else {
            return Access::Denied;
        };
        let allowed = match endpoint.actor.split_once(':') {
            Some(("slack", actor)) => profile.slack.as_ref().is_some_and(|settings| {
                settings
                    .allowed_users
                    .iter()
                    .any(|allowed| allowed == actor)
            }),
            Some(("telegram", actor)) => actor.parse::<i64>().ok().is_some_and(|id| {
                id > 0
                    && id.to_string() == actor
                    && profile
                        .telegram
                        .as_ref()
                        .is_some_and(|settings| settings.allowed_users.contains(&id))
            }),
            Some(("whatsapp", actor)) => {
                actor.strip_suffix("@s.whatsapp.net").is_some_and(|phone| {
                    profile.whatsapp.as_ref().is_some_and(|settings| {
                        settings
                            .allowed_users
                            .iter()
                            .any(|allowed| allowed == phone)
                    })
                })
            }
            _ => false,
        };
        if !allowed {
            Access::Denied
        } else if profile.permissions.managers.contains(&endpoint.actor) {
            Access::Manager
        } else {
            Access::Member
        }
    }
}

pub(crate) fn recognizes(text: &str) -> bool {
    text.split_whitespace().next() == Some("/handoff")
}

fn part(text: &str) -> (&str, &str) {
    text.trim_start()
        .split_once(char::is_whitespace)
        .map_or((text.trim_start(), ""), |(head, tail)| {
            (head, tail.trim_start())
        })
}

fn id(text: &str) -> Result<u64> {
    let value = text
        .trim()
        .parse::<u64>()
        .context("provide one handoff ID")?;
    ensure!(value > 0, "provide one handoff ID");
    Ok(value)
}

pub(crate) fn rendered(actor: &Endpoint, text: &str) -> String {
    if actor.actor.starts_with("slack:") {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    } else {
        text.to_owned()
    }
}

fn ids(items: impl IntoIterator<Item = u64>) -> String {
    let line = items
        .into_iter()
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() {
        "No matching handoffs.".into()
    } else {
        line
    }
}

pub(crate) enum Dispatch {
    Reply(String),
    Run(Box<crate::handoff::Handoff>),
}

pub(crate) fn dispatch(
    directory: &Path,
    policy: &impl Policy,
    actor: &Endpoint,
    private: bool,
    text: &str,
    now: u64,
) -> Result<Dispatch> {
    ensure!(
        private && policy.access(actor) != Access::Denied,
        "handoff not authorized"
    );
    let (name, tail) = part(text);
    ensure!(name == "/handoff", "unknown command");
    let (verb, args) = part(tail);
    if verb.is_empty() || (verb == "help" && args.is_empty()) {
        return Ok(Dispatch::Reply(
            concat!(
                "/handoff request PROFILE ACTOR NOTE\n",
                "/handoff pending • /handoff inspect ID\n",
                "/handoff approve ID • /handoff reject ID\n",
                "/handoff inbox • /handoff take ID • /handoff run ID",
            )
            .into(),
        ));
    }
    let mut store = Store::open(directory)?;
    Ok(Dispatch::Reply(match verb {
        "request" => {
            let (profile, rest) = part(args);
            let (recipient, note) = part(rest);
            let target = Endpoint {
                profile: profile.into(),
                actor: recipient.into(),
            };
            let id = store.request(policy, actor, &target, note, now)?;
            format!("Handoff #{id} requested. The source manager reviews first.")
        }
        "pending" if args.is_empty() => ids(store
            .pending(policy, actor, now)
            .into_iter()
            .map(|item| item.id)),
        "inspect" => {
            let id = id(args)?;
            let item = store
                .pending(policy, actor, now)
                .into_iter()
                .find(|item| item.id == id)
                .context("handoff unavailable")?;
            let note = format!(
                "Handoff #{id}\nFrom: {} / {}\nTo: {} / {}\nNote: {}",
                item.from.profile, item.from.actor, item.to.profile, item.to.actor, item.payload
            );
            rendered(actor, &note)
        }
        "approve" | "reject" => {
            let id = id(args)?;
            let approve = verb == "approve";
            store.review(policy, actor, id, approve, now)?;
            format!(
                "Handoff #{id} {}.",
                if approve {
                    "approved for this profile"
                } else {
                    "rejected"
                }
            )
        }
        "inbox" if args.is_empty() => ids(store.mailbox(policy, actor, now)),
        "run" => {
            return store
                .take(policy, actor, id(args)?, now)
                .map(Box::new)
                .map(Dispatch::Run);
        }
        "take" => {
            let id = id(args)?;
            let item = store.take(policy, actor, id, now)?;
            let note = format!(
                "Handoff #{id} from {} / {}\n{}",
                item.from.profile, item.from.actor, item.payload
            );
            rendered(actor, &note)
        }
        _ => bail!("unknown handoff command"),
    }))
}
