use super::{Reply, data, error, respond};
use crate::{settings_store, whatsapp};
use hyper::StatusCode as Code;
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
    cancel: Option<oneshot::Sender<()>>,
    updates: watch::Receiver<whatsapp::QrUpdate>,
    result: Arc<Mutex<Option<String>>>,
    task: tokio::task::JoinHandle<()>,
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
                return if attempt.profile == name {
                    data(
                        Code::OK,
                        json!({"message":"Resuming the existing WhatsApp pairing."}),
                    )
                } else {
                    error(
                        Code::CONFLICT,
                        "Another profile is already pairing WhatsApp.",
                    )
                };
            }
            let Ok((_, config)) = settings_store::snapshot(path) else {
                return error(Code::BAD_REQUEST, "Save valid settings first.");
            };
            let Some(cfg) = config.profiles.get(name).and_then(|p| p.whatsapp.clone()) else {
                return error(
                    Code::BAD_REQUEST,
                    "Enable and save WhatsApp settings first.",
                );
            };
            let parent = path.parent().expect("absolute config path").to_owned();
            let (send, updates) = watch::channel(whatsapp::QrUpdate::default());
            let (cancel, stop) = oneshot::channel();
            let profile = name.to_owned();
            let result = Arc::new(Mutex::new(None));
            let outcome = result.clone();
            let target = profile.clone();
            let task = tokio::spawn(async move {
                let message = match whatsapp::pair_qr(&parent, &target, &cfg, send, stop).await {
                    Ok(()) => "WhatsApp linked. Start or restart the messaging gateway.".into(),
                    Err(e) => e.to_string(),
                };
                *outcome.lock().expect("pairing outcome lock") = Some(message);
            });
            *active = Some(Attempt {
                profile,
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
        if let Some(message) = active.result.lock().expect("pairing outcome lock").as_ref() {
            return data(Code::OK, json!({"done":true,"message":message}));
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
        assert_eq!(resumed.status(), Code::OK);
        assert_eq!(other.status(), Code::CONFLICT);
        pairing.cancel().await;
    }
}
