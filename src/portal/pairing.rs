use super::{Reply, data, error, respond};
use crate::{settings_store, whatsapp};
use hyper::StatusCode as Code;
use lauren::config::WhatsApp;
use serde_json::{Value, json};
use std::{
    fmt::Write,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::sync::{Mutex as AsyncMutex, oneshot, watch};

#[derive(Default)]
pub struct Pairing(AsyncMutex<Option<Attempt>>);
struct Attempt {
    profile: String,
    account: String,
    cancel: Option<oneshot::Sender<()>>,
    updates: watch::Receiver<whatsapp::QrUpdate>,
    result: Arc<Mutex<Option<(bool, String)>>>,
    task: tokio::task::JoinHandle<()>,
}
fn pairing_config(
    saved: Option<&WhatsApp>,
    requested: Option<&Value>,
) -> Result<WhatsApp, &'static str> {
    let Some(value) = requested else {
        return saved
            .cloned()
            .ok_or("Enter the WhatsApp handset number with its country code.");
    };
    let raw = value
        .as_str()
        .ok_or("Enter a valid WhatsApp handset number.")?
        .trim();
    let number = raw.strip_prefix('+').unwrap_or(raw);
    if !(5..=15).contains(&number.len())
        || number.starts_with('0')
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("Enter the WhatsApp handset number with its country code, digits only.");
    }
    if let Some(cfg) = saved {
        if cfg.account != number {
            return Err("The handset does not match this profile's saved WhatsApp number.");
        }
        return Ok(cfg.clone());
    }
    // Pairing alone does not save, enable, or grant access to a channel.
    Ok(WhatsApp {
        account: number.to_owned(),
        allowed_users: Vec::new(),
        policy: Default::default(),
    })
}
impl Pairing {
    pub async fn cancel(&self) {
        if let Some(mut active) = self.0.lock().await.take() {
            if let Some(cancel) = active.cancel.take() {
                let _ = cancel.send(());
            }
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(12), &mut active.task).await;
        }
    }
    pub async fn handle(&self, route: &str, path: &Path, body: &Value) -> Reply {
        let Some(name) = body["name"]
            .as_str()
            .filter(|s| settings_store::name_valid(s))
        else {
            return error(Code::BAD_REQUEST, "Choose a saved profile.");
        };
        let mut active = self.0.lock().await;
        if route == "/api/pair" {
            if let Some(attempt) = active.as_ref().filter(|a| !a.task.is_finished()) {
                let number_matches = body.get("account").is_none_or(|v| {
                    v.as_str().is_some_and(|s| {
                        let s = s.trim();
                        s.strip_prefix('+').unwrap_or(s) == attempt.account
                    })
                });
                return if attempt.profile == name && number_matches {
                    data(
                        Code::OK,
                        json!({"message":"Resuming the existing WhatsApp pairing."}),
                    )
                } else {
                    error(
                        Code::CONFLICT,
                        "Another WhatsApp pairing is already in progress.",
                    )
                };
            }
            let Ok((_, config)) = settings_store::snapshot(path) else {
                return error(Code::BAD_REQUEST, "Save valid settings first.");
            };
            let Some(saved) = config.profiles.get(name) else {
                return error(Code::BAD_REQUEST, "Choose a saved profile.");
            };
            let cfg = match pairing_config(saved.whatsapp.as_ref(), body.get("account")) {
                Ok(cfg) => cfg,
                Err(message) => return error(Code::BAD_REQUEST, message),
            };
            if config.profiles.iter().any(|(other, profile)| {
                other != name
                    && profile
                        .whatsapp
                        .as_ref()
                        .is_some_and(|w| w.account == cfg.account)
            }) {
                return error(
                    Code::CONFLICT,
                    "This handset is already configured for another profile.",
                );
            }
            let account = cfg.account.clone();
            let parent = path.parent().expect("absolute config path").to_owned();
            if whatsapp::locally_linked(&parent, name, &account) {
                return data(
                    Code::OK,
                    json!({"done":true,"linked":true,"message":"WhatsApp is already linked on this server. Configure access below; no QR scan is needed."}),
                );
            }
            let (send, updates) = watch::channel(whatsapp::QrUpdate::default());
            let (cancel, stop) = oneshot::channel();
            let profile = name.to_owned();
            let result = Arc::new(Mutex::new(None));
            let outcome = result.clone();
            let target = profile.clone();
            let task = tokio::spawn(async move {
                let outcome_value = match whatsapp::pair_qr(&parent, &target, &cfg, send, stop).await {
                    Ok(()) => (true, "WhatsApp linked. Set access in Channel settings before starting the gateway.".into()),
                    Err(e) => (false, e.to_string()),
                };
                *outcome.lock().expect("pairing outcome lock") = Some(outcome_value);
            });
            *active = Some(Attempt {
                profile,
                account,
                cancel: Some(cancel),
                updates,
                result,
                task,
            });
            return data(
                Code::OK,
                json!({"message":"Waiting for WhatsApp to provide a QR code."}),
            );
        }
        let Some(active) = active.as_mut().filter(|a| a.profile == name) else {
            return error(Code::NOT_FOUND, "No pairing attempt for this profile.");
        };
        if route == "/api/cancel" {
            if let Some(cancel) = active.cancel.take() {
                let _ = cancel.send(());
            }
            return data(Code::OK, json!({"message":"Stopping the pairing attempt."}));
        }
        if let Some((linked, message)) =
            active.result.lock().expect("pairing outcome lock").as_ref()
        {
            return data(
                Code::OK,
                json!({"done":true,"linked":linked,"message":message}),
            );
        }
        let update = active.updates.borrow();
        if let Some(frame) = update.frame() {
            let width = frame.width();
            let mut svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {width}" shape-rendering="crispEdges"><path fill="white" d="M0 0h{width}v{width}H0Z"/><path fill="black" d=""#
            );
            for y in 0..width {
                for x in 0..width {
                    if frame.dark(x, y) {
                        write!(svg, "M{x} {y}h1v1h-1Z").unwrap();
                    }
                }
            }
            svg.push_str("\"/></svg>");
            if !frame.is_expired() {
                let mut response = respond(Code::OK, "image/svg+xml", svg);
                if let Some(left) = update.seconds_remaining() {
                    response
                        .headers_mut()
                        .insert("x-qr-seconds", (left.to_string()).parse().unwrap());
                }
                return response;
            }
        }
        data(Code::OK, json!({"done":false,"message":update.status()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unconfigured_profile_can_pair_without_authorizing_contacts() {
        let new = pairing_config(None, Some(&json!(" +15555550101 "))).unwrap();
        assert_eq!(new.account, "15555550101");
        assert!(new.allowed_users.is_empty());
        for bad in [
            json!(null),
            json!(42),
            json!("0123456"),
            json!("++15555550101"),
            json!("../escape"),
            json!("1555555010112345"),
        ] {
            assert!(pairing_config(None, Some(&bad)).is_err());
        }
        assert!(pairing_config(None, None).is_err());

        let existing = WhatsApp {
            account: new.account,
            allowed_users: vec!["15555550102".into()],
            policy: Default::default(),
        };
        assert_eq!(
            pairing_config(Some(&existing), None).unwrap().allowed_users,
            existing.allowed_users
        );
        assert!(pairing_config(Some(&existing), Some(&json!("15555550103"))).is_err());
    }

    #[tokio::test]
    async fn reopening_the_portal_can_resume_its_existing_pairing() {
        let pairing = Pairing::default();
        let (send, updates) = watch::channel(whatsapp::QrUpdate::default());
        let (cancel, stop) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _keep_open = send;
            let _ = stop.await;
        });
        *pairing.0.lock().await = Some(Attempt {
            profile: "personal".into(),
            account: "15555550101".into(),
            cancel: Some(cancel),
            updates,
            result: Arc::new(Mutex::new(None)),
            task,
        });
        let path = Path::new("/unused-settings");
        let resumed = pairing
            .handle("/api/pair", path, &json!({"name":"personal"}))
            .await;
        let other = pairing
            .handle("/api/pair", path, &json!({"name":"work"}))
            .await;
        let wrong_number = pairing
            .handle(
                "/api/pair",
                path,
                &json!({"name":"personal","account":"15555550103"}),
            )
            .await;
        assert_eq!(wrong_number.status(), Code::CONFLICT);
        assert_eq!(resumed.status(), Code::OK);
        assert_eq!(other.status(), Code::CONFLICT);
        pairing.cancel().await;
    }
}
