pub fn slack_thread(event: &serde_json::Value) -> Option<&str> {
    event["thread_ts"].as_str().or_else(|| event["ts"].as_str())
}
pub fn telegram_private(event: &serde_json::Value) -> Option<(i64, i64, &str)> {
    if event["chat"]["type"] != "private" || event["from"]["is_bot"] == true {
        return None;
    }
    Some((
        event["chat"]["id"].as_i64()?,
        event["from"]["id"].as_i64()?,
        event["text"].as_str()?,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn slack_targets_thread_root() {
        assert_eq!(
            slack_thread(&json!({"ts":"5.001","thread_ts":"4.001"})),
            Some("4.001")
        );
        assert_eq!(slack_thread(&json!({"ts":"5.001"})), Some("5.001"));
    }
    #[test]
    fn telegram_ignores_groups_and_bots() {
        assert_eq!(
            telegram_private(
                &json!({"chat":{"type":"private","id":1},"from":{"id":2},"text":"Hi"})
            ),
            Some((1, 2, "Hi"))
        );
        assert!(
            telegram_private(&json!({"chat":{"type":"group","id":1},"from":{"id":2},"text":"Hi"}))
                .is_none()
        );
        assert!(
            telegram_private(
                &json!({"chat":{"type":"private","id":1},"from":{"id":2,"is_bot":true},"text":"Hi"})
            )
            .is_none()
        );
    }
}

pub mod builtin_tools;
pub mod config;
pub mod provider;
pub mod provider_catalog;
pub mod slack_events;
pub mod slack_oauth;

pub fn slack_ingress(event: &serde_json::Value) -> Option<(&str, &str, &str, &str)> {
    let is_mention = event["type"] == "app_mention";
    let is_dm = event["type"] == "message" && event["channel_type"] == "im";
    if (!is_mention && !is_dm) || !event["bot_id"].is_null() || !event["subtype"].is_null() {
        return None;
    }
    let mut text = event["text"].as_str()?.trim();
    if is_mention && text.starts_with("<@") {
        text = text.split_once('>')?.1.trim();
    }
    Some((
        event["channel"].as_str()?,
        event["user"].as_str()?,
        slack_thread(event)?,
        text,
    ))
}

pub fn slack_payload(channel: &str, thread: &str, text: &str) -> serde_json::Value {
    serde_json::json!({"channel":channel,"thread_ts":thread,"text":text,
        "unfurl_links":false,"unfurl_media":false,"mrkdwn":false})
}

pub fn telegram_payload(chat: i64, text: &str) -> serde_json::Value {
    serde_json::json!({"chat_id":chat,"text":text,"link_preview_options":{"is_disabled":true}})
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn routes_human_mention_to_thread_and_ignores_bot_echoes() {
        let mut event = json!({"type":"app_mention","channel":"C1","user":"U1","ts":"5.001",
            "thread_ts":"4.001","text":"<@BOT> hey"});
        let (channel, _, root, text) = slack_ingress(&event).unwrap();
        assert_eq!(slack_payload(channel, root, text)["thread_ts"], "4.001");
        event["bot_id"] = json!("B1");
        assert!(slack_ingress(&event).is_none());
    }

    #[test]
    fn telegram_replies_without_quoting() {
        let output = telegram_payload(91, "hey");
        assert_eq!(output["chat_id"], 91);
        assert!(output.get("reply_parameters").is_none());
    }
}

pub mod delivery;
pub mod stream;
pub mod vault;
