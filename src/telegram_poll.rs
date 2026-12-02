use serde_json::Value;
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Throttled(Option<Duration>),
    Conflict,
    InvalidCredentials,
    Malformed,
    Transient,
}

pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_RETRY_SECONDS: u64 = 24 * 60 * 60;

// Telegram can choose a new random update ID after a week of inactivity.
const CURSOR_MAX_AGE: u64 = 2 * 24 * 60 * 60;

#[derive(Default)]
pub struct Cursor(Option<(i64, u64)>);

impl Cursor {
    pub fn advance(&mut self, id: i64, observed_at: Option<u64>) -> i64 {
        let next = id + 1; // The parser guarantees overflow cannot occur.
        self.0 = observed_at.map(|time| (next, time));
        next
    }

    pub fn for_poll(&mut self, now: Option<u64>) -> i64 {
        if let (Some((next, observed_at)), Some(now)) = (self.0, now)
            && now
                .checked_sub(observed_at)
                .is_some_and(|age| age < CURSOR_MAX_AGE)
        {
            return next;
        }
        // Poll from the first unconfirmed update; durable receipts still suppress replay.
        self.0 = None;
        0
    }
}

// Validate the entire batch before allowing getUpdates to acknowledge any part of it.
fn ordered(mut updates: Vec<Value>) -> Result<Vec<Value>, Failure> {
    if updates.iter().any(|update| {
        !update["update_id"]
            .as_i64()
            .is_some_and(|id| (1..i64::MAX).contains(&id))
    }) {
        return Err(Failure::Malformed);
    }
    updates.sort_by_key(|update| update["update_id"].as_i64());
    Ok(updates)
}

pub fn parse(status: u16, retry_header: Option<&str>, body: &[u8]) -> Result<Vec<Value>, Failure> {
    if body.len() > MAX_BODY_BYTES {
        return Err(Failure::Malformed);
    }
    let doc = serde_json::from_slice::<Value>(body).ok();
    let application_status = doc
        .as_ref()
        .filter(|v| v["ok"] == false)
        .and_then(|v| v["error_code"].as_u64())
        .and_then(|v| u16::try_from(v).ok());
    match if (200..300).contains(&status) {
        application_status.unwrap_or(status)
    } else {
        status
    } {
        429 | 503 => {
            let head = retry_header
                .and_then(|h| h.parse::<u64>().ok())
                .filter(|&v| v > 0);
            let json = doc
                .as_ref()
                .and_then(|v| v["parameters"]["retry_after"].as_u64())
                .filter(|&v| v > 0);
            let seconds = head
                .into_iter()
                .chain(json)
                .max()
                .map(|n| n.min(MAX_RETRY_SECONDS));
            if status == 503 && seconds.is_none() {
                Err(Failure::Transient)
            } else {
                Err(Failure::Throttled(seconds.map(Duration::from_secs)))
            }
        }
        409 => Err(Failure::Conflict),
        401 | 403 => Err(Failure::InvalidCredentials),
        200..=299 => match doc {
            Some(mut response) if response["ok"] == true => match response["result"].take() {
                Value::Array(updates) => ordered(updates),
                _ => Err(Failure::Malformed),
            },
            Some(response) if response["ok"] == false => Err(Failure::Transient),
            _ => Err(Failure::Malformed),
        },
        _ => Err(Failure::Transient),
    }
}

pub fn delay(failure: &Failure, backoff: Duration) -> Duration {
    let floor = match failure {
        Failure::Throttled(Some(retry)) => *retry,
        Failure::Conflict | Failure::InvalidCredentials => Duration::from_secs(30),
        _ => Duration::ZERO,
    };
    floor.max(backoff)
}

impl Failure {
    pub fn summary(&self) -> &'static str {
        match self {
            Self::Throttled(_) => "rate limited",
            Self::Conflict => "polling conflict; check for another poller or an active webhook",
            Self::InvalidCredentials => "bot credentials rejected",
            Self::Malformed => "invalid polling response",
            Self::Transient => "polling transport unavailable",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_a_stale_cursor_before_polling_and_accepts_a_lower_id() {
        let mut cursor = Cursor::default();
        cursor.advance(9000, Some(1000));
        assert_eq!(cursor.for_poll(Some(1000 + CURSOR_MAX_AGE - 1)), 9001);
        assert_eq!(cursor.for_poll(Some(1000 + CURSOR_MAX_AGE)), 0);
        cursor.advance(100, Some(1000 + CURSOR_MAX_AGE));
        assert_eq!(cursor.for_poll(Some(1001 + CURSOR_MAX_AGE)), 101);
    }

    #[test]
    fn forgets_a_cursor_if_system_time_is_unavailable_or_moves_backward() {
        let mut cursor = Cursor::default();
        cursor.advance(42, Some(1000));
        assert_eq!(cursor.for_poll(Some(999)), 0);
        cursor.advance(42, Some(1000));
        assert_eq!(cursor.for_poll(None), 0);
    }

    #[test]
    fn consumes_explicit_update_arrays_only() {
        assert_eq!(parse(200, None, br#"{"ok":true,"result":[]}"#), Ok(vec![]));
        assert_eq!(
            parse(200, None, br#"{"ok":true,"result":null}"#),
            Err(Failure::Malformed)
        );
        assert_eq!(parse(200, None, b"not json"), Err(Failure::Malformed));
    }

    #[test]
    fn sorts_updates_before_the_confirming_offset_can_advance() {
        let updates = parse(
            200,
            None,
            br#"{"ok":true,"result":[{"update_id":5},{"update_id":3},{"update_id":4}]}"#,
        )
        .unwrap();
        assert_eq!(
            updates
                .iter()
                .map(|v| v["update_id"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            [3, 4, 5],
        );
    }

    #[test]
    fn refuses_a_batch_if_an_update_has_no_safe_confirming_offset() {
        for body in [
            br#"{"ok":true,"result":[{"update_id":5},{}]}"#.as_slice(),
            br#"{"ok":true,"result":[{"update_id":0}]}"#,
            br#"{"ok":true,"result":[{"update_id":-1}]}"#,
            br#"{"ok":true,"result":[{"update_id":9223372036854775807}]}"#,
        ] {
            assert_eq!(parse(200, None, body), Err(Failure::Malformed));
        }
    }

    #[test]
    fn respects_body_and_header_rate_limits_without_tight_retries() {
        let blocked = parse(
            429,
            Some("20"),
            br#"{"ok":false,"error_code":429,"parameters":{"retry_after":40}}"#,
        )
        .unwrap_err();
        assert_eq!(blocked, Failure::Throttled(Some(Duration::from_secs(40))));
        assert_eq!(
            delay(&blocked, Duration::from_secs(2)),
            Duration::from_secs(40)
        );
        assert_eq!(
            parse(
                200,
                None,
                br#"{"ok":false,"error_code":429,"parameters":{"retry_after":17}}"#
            ),
            Err(Failure::Throttled(Some(Duration::from_secs(17))))
        );
        assert_eq!(parse(429, Some("0"), b""), Err(Failure::Throttled(None)));
    }

    #[test]
    fn backs_off_for_conflicts_without_logging_remote_content() {
        assert_eq!(
            parse(409, None, br#"{"description":"untrusted string"}"#),
            Err(Failure::Conflict)
        );
        assert_eq!(parse(403, None, b""), Err(Failure::InvalidCredentials));
        assert_eq!(parse(502, None, b"upstream error"), Err(Failure::Transient));
        assert_eq!(
            delay(&Failure::Conflict, Duration::from_secs(2)),
            Duration::from_secs(30)
        );
        assert_eq!(
            delay(&Failure::Transient, Duration::from_secs(60)),
            Duration::from_secs(60)
        );
    }
}
