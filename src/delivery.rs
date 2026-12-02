#[derive(Default)]
pub enum SlackPreview {
    #[default]
    None,
    Tracked(String),
    Unconfirmed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Final {
    None,
    Post,
    Update(String),
    Delete(String),
}

impl SlackPreview {
    pub fn from_response(response: Option<&serde_json::Value>, expected_channel: &str) -> Self {
        let Some(response) = response else {
            return Self::Unconfirmed;
        };
        if response["ok"] != true || response["channel"].as_str() != Some(expected_channel) {
            return Self::Unconfirmed;
        }
        let Some(ts) = response["ts"].as_str() else {
            return Self::Unconfirmed;
        };
        let valid_part = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if ts
            .split_once('.')
            .is_some_and(|(seconds, subseconds)| valid_part(seconds) && valid_part(subseconds))
        {
            Self::Tracked(ts.to_owned())
        } else {
            Self::Unconfirmed
        }
    }

    pub fn finish(self, success: bool) -> Final {
        match (self, success) {
            (Self::None, true) => Final::Post,
            (Self::Tracked(ts), true) => Final::Update(ts),
            (Self::Tracked(ts), false) => Final::Delete(ts),
            _ => Final::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn slack_preview_completion_edits_or_deletes_the_confirmed_message() {
        let response = json!({"ok":true,"ts":"123.456","channel":"C1"});
        assert_eq!(
            SlackPreview::from_response(Some(&response), "C1").finish(true),
            Final::Update("123.456".into())
        );
        assert_eq!(
            SlackPreview::from_response(Some(&response), "C1").finish(false),
            Final::Delete("123.456".into())
        );
    }

    #[test]
    fn slack_ambiguous_preview_never_posts_a_second_reply() {
        let replies = [
            json!({"ok":false,"ts":"123.456","channel":"C1"}),
            json!({"ok":true,"channel":"C1"}),
            json!({"ok":true,"ts":" ","channel":"C1"}),
            json!({"ok":true,"ts":"123.invalid","channel":"C1"}),
            json!({"ok":true,"ts":"123.456","channel":"C2"}),
            json!({"ok":true,"ts":"123.456"}),
        ];
        for response in &replies {
            assert_eq!(
                SlackPreview::from_response(Some(response), "C1").finish(true),
                Final::None
            );
            assert_eq!(
                SlackPreview::from_response(Some(response), "C1").finish(false),
                Final::None
            );
        }
        assert_eq!(
            SlackPreview::from_response(None, "C1").finish(true),
            Final::None
        );
        assert_eq!(SlackPreview::None.finish(true), Final::Post);
    }
}
