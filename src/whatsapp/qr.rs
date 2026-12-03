//! Local WhatsApp pairing. QR payloads never enter local logs or files.
use super::{Account, Bot, BotHandle, Event, EventKind};
use anyhow::{Context, Result, bail, ensure};
use lauren::config::WhatsApp;
use qrcodegen::{QrCode, QrCodeEcc};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};
use whatsapp_rust::{
    RunCompletionReason, bot::BotRunOutcome, prelude::EventDelivery,
    types::events::ConnectFailureReason,
};
use zeroize::Zeroizing;

const QUIET: usize = 4;
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(180);
const FIRST_QR_TIMEOUT: Duration = Duration::from_secs(30);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Display-only, expiring pairing picture. Do not add Debug or serialization.
#[derive(Clone)]
pub struct QrFrame {
    width: usize,
    pixels: Zeroizing<Vec<u8>>,
    expires: Instant,
}

impl QrFrame {
    fn encode(payload: &str, validity: Duration) -> Result<Self> {
        ensure!(
            !payload.is_empty() && payload.len() <= 2048 && !validity.is_zero(),
            "invalid WhatsApp QR data"
        );
        let expires = Instant::now()
            .checked_add(validity.min(ATTEMPT_TIMEOUT))
            .context("invalid WhatsApp QR expiry")?;
        let code = QrCode::encode_binary(payload.as_bytes(), QrCodeEcc::Low)
            .map_err(|_| anyhow::anyhow!("could not render WhatsApp pairing QR"))?;
        let width = code.size() as usize + QUIET * 2;
        let pixels = Zeroizing::new(
            (0..width)
                .flat_map(|y| {
                    let code = &code;
                    (0..width).map(move |x| {
                        u8::from(code.get_module(x as i32 - QUIET as i32, y as i32 - QUIET as i32))
                    })
                })
                .collect(),
        );
        Ok(Self {
            width,
            pixels,
            expires,
        })
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.width
            && y < self.width
            && !self.is_expired()
            && self.pixels[y * self.width + x] == 1
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Opening,
    Connecting,
    Reconnecting,
    ServiceBusy,
    WaitingForQr,
    Displaying,
    Finishing,
}

/// Status and in-memory picture for one pairing attempt. Never serialize it.
#[derive(Clone, Default)]
pub struct QrUpdate {
    stage: Stage,
    frame: Option<QrFrame>,
    deadline: Option<Instant>,
}

impl QrUpdate {
    pub fn frame(&self) -> Option<&QrFrame> {
        self.frame.as_ref().filter(|frame| !frame.is_expired())
    }

    pub fn seconds_remaining(&self) -> Option<u64> {
        let deadline = self.frame().map(|frame| frame.expires).or(self.deadline)?;
        let duration = deadline.saturating_duration_since(Instant::now());
        Some(duration.as_secs() + u64::from(duration.subsec_nanos() != 0))
    }

    pub fn status(&self) -> &'static str {
        match self.stage {
            Stage::Opening => "Opening private WhatsApp device state…",
            Stage::Connecting => "Connecting to WhatsApp; waiting for the first QR…",
            Stage::Reconnecting => "WhatsApp connection restarted; waiting for a fresh QR…",
            Stage::ServiceBusy => "WhatsApp reports a service error; waiting to reconnect…",
            Stage::WaitingForQr => "Waiting for a fresh QR from WhatsApp…",
            Stage::Displaying if self.frame().is_some() => {
                "Scan this QR with the configured handset."
            }
            Stage::Displaying => "This QR expired; waiting for the replacement…",
            Stage::Finishing => "Finishing and releasing local WhatsApp state…",
        }
    }
}

struct Display {
    updates: watch::Sender<QrUpdate>,
    closed: Mutex<bool>,
    first_deadline: Instant,
    attempt_deadline: Instant,
    first_seen: watch::Sender<bool>,
}

impl Display {
    fn show(&self, stage: Stage, frame: Option<QrFrame>) {
        if let Ok(closed) = self.closed.lock()
            && !*closed
        {
            let shown = frame.is_some();
            let deadline = if shown || *self.first_seen.borrow() {
                self.attempt_deadline
            } else {
                self.first_deadline
            };
            self.updates.send_replace(QrUpdate {
                stage,
                frame,
                deadline: Some(deadline),
            });
            if shown {
                self.first_seen.send_replace(true);
            }
        }
    }

    fn close(&self) {
        if let Ok(mut closed) = self.closed.lock() {
            *closed = true;
        }
        self.updates.send_replace(QrUpdate {
            stage: Stage::Finishing,
            ..Default::default()
        });
    }
}

struct ClearOnDrop(Arc<Display>);
impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct AbortOnDrop(Option<BotHandle>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = &self.0 {
            handle.abort();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Paired,
    Rejected,
    AccountMismatch,
    LoggedOut,
    ClientOutdated,
    TemporarilyBlocked,
    ConnectionRefused,
    FirstQrTimeout,
    QrExhausted,
    InvalidQr,
    Cancelled,
    Expired,
    TransportStopped,
}

fn pairing_outcome(event: &Event, account: &str) -> Option<End> {
    match event {
        Event::PairSuccess(e) if e.id.is_pn() && e.id.user.as_str() == account => Some(End::Paired),
        Event::PairSuccess(_) => Some(End::AccountMismatch),
        Event::PairError(_) => Some(End::Rejected),
        Event::LoggedOut(_) => Some(End::LoggedOut),
        Event::ClientOutdated(_) => Some(End::ClientOutdated),
        Event::TemporaryBan(_) => Some(End::TemporarilyBlocked),
        Event::PairingQrCodesExhausted(_) => Some(End::QrExhausted),
        Event::ConnectFailure(e) if e.reason == ConnectFailureReason::TempBanned => {
            Some(End::TemporarilyBlocked)
        }
        Event::ConnectFailure(e) if !e.reason.should_reconnect() => Some(End::ConnectionRefused),
        _ => None,
    }
}

/// Run one explicitly requested attempt. Cancel by sending or dropping the
/// oneshot, or by dropping the last frame receiver. Don't abort the pairing task
/// on ordinary exit; let it finish disconnecting and releasing the store.
pub async fn pair_qr(
    parent: &Path,
    profile: &str,
    cfg: &WhatsApp,
    updates: watch::Sender<QrUpdate>,
    mut cancel: oneshot::Receiver<()>,
) -> Result<()> {
    ensure!(
        !profile.is_empty()
            && profile
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && (5..=15).contains(&cfg.account.len())
            && !cfg.account.starts_with('0')
            && cfg.account.bytes().all(|b| b.is_ascii_digit()),
        "invalid WhatsApp pairing profile or account"
    );
    let started = Instant::now();
    let (first_seen, mut first) = watch::channel(false);
    let display = Arc::new(Display {
        updates,
        closed: Mutex::new(false),
        first_deadline: started + FIRST_QR_TIMEOUT,
        attempt_deadline: started + ATTEMPT_TIMEOUT,
        first_seen,
    });
    let _clear = ClearOnDrop(display.clone());
    display.show(Stage::Opening, None);
    let (status, mut result) = watch::channel(None);
    let event_display = display.clone();
    let expected = cfg.account.clone();
    let deadline = tokio::time::sleep_until(display.attempt_deadline.into());
    tokio::pin!(deadline);
    let first_deadline = tokio::time::sleep_until(display.first_deadline.into());
    tokio::pin!(first_deadline);
    let initialize = async {
        let account = Account::open(parent, profile, cfg)
            .map_err(|_| anyhow::anyhow!("cannot open private WhatsApp state; stop the daemon and verify the state directory is private"))?;
        let db = account.device_store(cfg, false).await?;
        let bot = Bot::builder()
            .with_backend(db)
            .skip_history_sync()
            // Preserve QR and disconnect order. Independent callbacks can
            // otherwise erase a replacement QR after reconnect.
            .with_event_delivery(EventDelivery::Ordered { capacity: 16 })
            .on_event_for(
                &[
                    EventKind::PairingQrCode,
                    EventKind::PairSuccess,
                    EventKind::PairError,
                    EventKind::LoggedOut,
                    EventKind::PairingQrCodesExhausted,
                    EventKind::Disconnected,
                    EventKind::ConnectFailure,
                    EventKind::ClientOutdated,
                    EventKind::TemporaryBan,
                ],
                move |event, _| {
                    let mut outcome = pairing_outcome(&event, &expected);
                    match event.as_ref() {
                        Event::PairingQrCode(qr) if qr.timeout.is_zero() => {
                            event_display.show(Stage::WaitingForQr, None);
                        }
                        Event::PairingQrCode(qr) => match QrFrame::encode(&qr.code, qr.timeout) {
                            Ok(frame) => event_display.show(Stage::Displaying, Some(frame)),
                            Err(_) => outcome = Some(End::InvalidQr),
                        },
                        Event::Disconnected(_) => event_display.show(Stage::Reconnecting, None),
                        Event::ConnectFailure(_) if outcome.is_none() => {
                            event_display.show(Stage::ServiceBusy, None)
                        }
                        _ => {}
                    }
                    if let Some(outcome) = outcome {
                        event_display.close();
                        status.send_if_modified(|previous| {
                            if previous.is_some() {
                                return false;
                            }
                            *previous = Some(outcome);
                            true
                        });
                    }
                    async {}
                },
            )
            .build()
            .await
            .map_err(|_| anyhow::anyhow!("could not initialize the WhatsApp transport; verify connectivity before retrying"))?;
        Ok::<_, anyhow::Error>((account, bot))
    };
    let (account, bot) = tokio::select! {
        biased;
        _ = &mut cancel => bail!("WhatsApp QR pairing cancelled"),
        _ = display.updates.closed() => bail!("WhatsApp QR pairing cancelled"),
        _ = &mut first_deadline => bail!("could not open WhatsApp pairing state within 30 seconds; check local state and retry"),
        established = initialize => established?,
    };

    display.show(Stage::Connecting, None);
    let mut guard = AbortOnDrop(Some(bot.spawn()));
    let handle = guard.0.as_mut().context("WhatsApp pairing did not start")?;
    let client = handle.client();
    let released = client.store_release();
    let outcome = loop {
        let awaiting_first = !*first.borrow_and_update();
        tokio::select! {
            biased;
            changed = result.changed() => break if changed.is_ok() {
                result.borrow().unwrap_or(End::TransportStopped)
            } else {
                End::TransportStopped
            },
            _ = &mut cancel => break End::Cancelled,
            _ = display.updates.closed() => break End::Cancelled,
            _ = &mut deadline => break End::Expired,
            _ = &mut first_deadline, if awaiting_first => break End::FirstQrTimeout,
            _ = first.changed(), if awaiting_first => {},
            _ = &mut *handle => break End::TransportStopped,
        }
    };
    display.close();

    if outcome == End::TransportStopped {
        drop(guard);
        drop(client);
        let released = tokio::time::timeout(CLEANUP_TIMEOUT, released.wait()).await;
        let reason = if *first.borrow() {
            "WhatsApp disconnected before a scan was confirmed"
        } else {
            "WhatsApp disconnected without issuing a QR; check connectivity or try phone-number pairing"
        };
        if released.is_ok() {
            bail!("{reason}")
        }
        bail!(
            "{reason}. Local device state release was not confirmed; reopen setup before retrying."
        );
    }
    let stop = tokio::time::timeout(CLEANUP_TIMEOUT, async {
        let cleanup = client.shutdown().await;
        let running = handle.await;
        cleanup.is_clean()
            && matches!(
                running,
                BotRunOutcome::Completed(RunCompletionReason::ShutdownRequested)
            )
    })
    .await;
    if matches!(stop, Ok(true)) {
        guard.0.take();
    }
    drop(guard);
    drop(client);
    let store_released = tokio::time::timeout(CLEANUP_TIMEOUT, released.wait()).await;
    let clean = matches!(stop, Ok(true)) && store_released.is_ok();
    if outcome == End::Paired {
        ensure!(
            clean,
            "WhatsApp paired but local cleanup was unconfirmed; reopen setup"
        );
        account.device_store(cfg, true).await?;
        return Ok(());
    }
    let reason = match outcome {
        End::Paired => unreachable!(),
        End::Rejected => "WhatsApp rejected the scan; retry with a fresh code from Linked devices",
        End::AccountMismatch => {
            "a different handset was linked; unlink it there, then restore or replace the local pairing state"
        }
        End::LoggedOut => {
            "WhatsApp ended this linked-device session; check Linked devices and retry with valid pairing state"
        }
        End::ClientOutdated => {
            "WhatsApp rejected this client version; update Lauren before retrying"
        }
        End::TemporarilyBlocked => {
            "WhatsApp temporarily restricted this client; check the handset and do not retry repeatedly"
        }
        End::ConnectionRefused => {
            "WhatsApp refused the connection before pairing; check handset and service status"
        }
        End::FirstQrTimeout => {
            "WhatsApp issued no QR within 30 seconds; check network, proxy, and system clock, or try phone-number pairing"
        }
        End::QrExhausted => "WhatsApp ran out of pairing codes; start a fresh attempt",
        End::InvalidQr => "Lauren could not render the QR; try phone-number pairing",
        End::Cancelled => "WhatsApp QR pairing cancelled",
        End::Expired => {
            "WhatsApp pairing timed out without a confirmed scan; start a fresh attempt"
        }
        End::TransportStopped => "WhatsApp ended pairing before confirmation",
    };
    if clean {
        bail!("{reason}")
    }
    bail!("{reason}. Local cleanup was not confirmed; reopen setup before retrying.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_matrix_has_finder_and_quiet_zone() {
        let frame = QrFrame::encode("synthetic", Duration::from_secs(1)).unwrap();
        assert_eq!(frame.width(), 29);
        assert!((0..frame.width()).all(|x| !frame.dark(x, 3)));
        assert!(frame.dark(4, 4));
        assert!(frame.dark(7, 7));
        assert!(!frame.dark(5, 5));
        assert!(!frame.dark(usize::MAX, 5));
    }

    #[test]
    fn server_pairing_reasons_distinguish_terminal_rejection_from_retry() {
        use whatsapp_rust::types::events::{ConnectFailure, PairingQrCodesExhausted};

        let event = |reason| {
            Event::ConnectFailure(
                ConnectFailure::builder()
                    .reason(reason)
                    .message("untrusted server text".into())
                    .build(),
            )
        };
        assert!(
            pairing_outcome(&event(ConnectFailureReason::ServiceUnavailable), "fixture").is_none()
        );
        assert!(
            pairing_outcome(&event(ConnectFailureReason::BadUserAgent), "fixture")
                == Some(End::ConnectionRefused)
        );
        assert!(
            pairing_outcome(&event(ConnectFailureReason::TempBanned), "fixture")
                == Some(End::TemporarilyBlocked)
        );
        let no_more = Event::PairingQrCodesExhausted(
            PairingQrCodesExhausted::builder()
                .disconnected(true)
                .build(),
        );
        assert!(pairing_outcome(&no_more, "fixture") == Some(End::QrExhausted));
    }

    #[test]
    fn stale_frames_are_blank_and_closed_display_cannot_republish() {
        let mut frame = QrFrame::encode("synthetic", Duration::from_secs(1)).unwrap();
        frame.expires = Instant::now();
        assert!(frame.is_expired());
        assert!(!frame.dark(4, 4));
        assert!(QrFrame::encode("synthetic", Duration::ZERO).is_err());
        let (tx, rx) = watch::channel(QrUpdate::default());
        let (first_seen, first) = watch::channel(false);
        let display = Display {
            updates: tx,
            closed: Mutex::new(false),
            first_deadline: Instant::now() + FIRST_QR_TIMEOUT,
            attempt_deadline: Instant::now() + ATTEMPT_TIMEOUT,
            first_seen,
        };
        display.show(Stage::Connecting, None);
        assert!(rx.borrow().status().contains("first QR"));
        assert!(rx.borrow().seconds_remaining().unwrap() <= 30);
        assert!(!*first.borrow());
        display.show(Stage::Displaying, Some(frame.clone()));
        assert!(rx.borrow().frame.is_some());
        assert!(rx.borrow().frame().is_none());
        assert!(*first.borrow());
        display.close();
        display.show(Stage::Displaying, Some(frame));
        assert!(rx.borrow().frame().is_none());
        assert!(rx.borrow().status().contains("Finishing"));
    }

    #[test]
    fn only_matching_phone_number_can_confirm_pairing() {
        use whatsapp_rust::types::events::PairSuccess;

        let event = |id: &str| {
            Event::PairSuccess(
                PairSuccess::builder()
                    .id(id.parse().unwrap())
                    .lid("567890@lid".parse().unwrap())
                    .business_name(String::new())
                    .platform(String::new())
                    .build(),
            )
        };
        assert!(
            pairing_outcome(&event("15555550101@s.whatsapp.net"), "15555550101")
                == Some(End::Paired)
        );
        for id in ["15555550102@s.whatsapp.net", "15555550101@lid"] {
            assert!(pairing_outcome(&event(id), "15555550101") == Some(End::AccountMismatch));
        }
    }

    #[tokio::test]
    async fn cancelled_attempt_stops_before_opening_device_state() {
        let directory = tempfile::tempdir().unwrap();
        let (tx, rx) = watch::channel(QrUpdate::default());
        let (cancel, cancelled) = oneshot::channel();
        cancel.send(()).unwrap();
        let config: WhatsApp =
            toml::from_str("account = '15555550101'\nallowed_users = []").unwrap();
        let error = pair_qr(directory.path(), "personal", &config, tx, cancelled)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("cancelled"));
        assert!(rx.borrow().frame().is_none());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
