//! A private, bounded snapshot of one portal-managed messaging child's runtime.
//! Never records channel addresses, message IDs, credentials, or message bodies.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_PROFILES: usize = 256;
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 192 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Channel {
    Slack,
    Telegram,
    Whatsapp,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Transport {
    #[default]
    Starting,
    Ready,
    Reconnecting,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReplyState {
    Accepted,
    Unconfirmed,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    transport: Transport,
    last_inbound: Option<u64>,
    last_reply: Option<ReplyState>,
    last_reply_at: Option<u64>,
}

pub(crate) type Snapshot = BTreeMap<String, BTreeMap<Channel, Observation>>;

#[derive(Clone, Default)]
pub(crate) struct Monitor(Option<Arc<Mutex<Snapshot>>>);

fn timestamp() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs())
}

impl Monitor {
    pub(crate) fn enabled() -> Self {
        Self(Some(Arc::new(Mutex::new(Snapshot::new()))))
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        self.0
            .as_ref()
            .and_then(|items| items.lock().ok().map(|m| m.clone()))
            .unwrap_or_default()
    }

    pub(crate) fn channel(&self, profile: &str, channel: Channel) -> Reporter {
        let enabled = self.0.as_ref().is_some_and(|items| {
            let Ok(mut state) = items.lock() else {
                return false;
            };
            if state.len() >= MAX_PROFILES && !state.contains_key(profile) {
                return false;
            }
            state
                .entry(profile.to_owned())
                .or_default()
                .entry(channel)
                .or_default();
            true
        });
        Reporter {
            monitor: if enabled {
                self.clone()
            } else {
                Self::default()
            },
            profile: if enabled {
                profile.to_owned()
            } else {
                String::new()
            },
            channel,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Reporter {
    monitor: Monitor,
    profile: String,
    channel: Channel,
}

impl Reporter {
    fn change(&self, apply: impl FnOnce(&mut Observation)) {
        if let Some(items) = &self.monitor.0
            && let Ok(mut state) = items.lock()
            && let Some(item) = state
                .get_mut(&self.profile)
                .and_then(|channels| channels.get_mut(&self.channel))
        {
            apply(item);
        }
    }

    pub(crate) fn transport(&self, transport: Transport) {
        self.change(|item| item.transport = transport);
    }

    pub(crate) fn inbound(&self) {
        self.change(|item| item.last_inbound = timestamp());
    }

    pub(crate) fn reply(&self, state: ReplyState) {
        self.change(|item| {
            item.last_reply = Some(state);
            item.last_reply_at = timestamp();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports_are_process_scoped_and_keep_transport_and_replies_separate() {
        let m = Monitor::enabled();
        let wa = m.channel("example", Channel::Whatsapp);
        let telegram = m.channel("example", Channel::Telegram);
        let read = || m.snapshot()["example"][&Channel::Whatsapp].clone();
        assert_eq!(read().transport, Transport::Starting);
        assert!(read().last_reply.is_none());
        wa.transport(Transport::Ready);
        wa.inbound();
        telegram.reply(ReplyState::Accepted);
        assert!(read().last_inbound.is_some());
        assert!(read().last_reply.is_none());
        wa.reply(ReplyState::Unconfirmed);
        assert_eq!(read().last_reply, Some(ReplyState::Unconfirmed));
        wa.reply(ReplyState::Accepted);
        wa.transport(Transport::Reconnecting);
        let item = read();
        assert_eq!(item.last_reply, Some(ReplyState::Accepted));
        assert_eq!(item.transport, Transport::Reconnecting);
        let decoded: Snapshot =
            serde_json::from_slice(&serde_json::to_vec(&m.snapshot()).unwrap()).unwrap();
        assert_eq!(
            decoded["example"][&Channel::Whatsapp].last_reply,
            Some(ReplyState::Accepted)
        );
        assert!(!serde_json::to_string(&decoded).unwrap().contains("address"));
        assert!(Monitor::enabled().snapshot().is_empty());
    }
}
