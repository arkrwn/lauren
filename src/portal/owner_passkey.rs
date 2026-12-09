//! WebAuthn ceremony engine for one owner, with no storage or routing.
//!
//! The HTTP caller owns the existing outer transport gate, owner session,
//! password step-up, and atomic credential/session database operations.
use anyhow::{Context, Result, ensure};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use webauthn_rs::prelude::{
    DiscoverableAuthentication, DiscoverableKey, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};

const TTL: Duration = Duration::from_secs(120);
const MAX_ATTEMPTS: usize = 32;
const MAX_BOUND_ATTEMPTS: usize = 2;
const MAX_CREDENTIALS: usize = 16;

/// Digest of the validated owner session, or of an independent random
/// 32-byte pre-authentication browser cookie. Never use a body parameter.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Binding {
    Enrollment([u8; 32]),
    SignIn([u8; 32]),
}

/// Read from trusted SQLite only. The router must exclude revoked records.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredPasskey {
    owner: Uuid,
    credential: Passkey,
}

impl StoredPasskey {
    pub(super) fn public_id(&self) -> String {
        ring::digest::digest(&ring::digest::SHA256, self.credential_id())
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
    pub(super) fn owner(&self) -> Uuid {
        self.owner
    }
    pub(super) fn credential_id(&self) -> &[u8] {
        self.credential.cred_id().as_ref()
    }
}

/// Only this opaque attempt ID and these public options go to the browser.
#[derive(Serialize)]
pub(super) struct Options {
    pub(super) attempt: String,
    #[serde(rename = "publicKey")]
    pub(super) public_key: Value,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Purpose {
    Registration,
    Activation,
    SignIn,
}

enum Ceremony {
    Registration {
        owner: Uuid,
        state: PasskeyRegistration,
    },
    Activation {
        candidate: Box<StoredPasskey>,
        state: DiscoverableAuthentication,
    },
    SignIn(DiscoverableAuthentication),
}

impl Ceremony {
    fn purpose(&self) -> Purpose {
        match self {
            Self::Registration { .. } => Purpose::Registration,
            Self::Activation { .. } => Purpose::Activation,
            Self::SignIn(_) => Purpose::SignIn,
        }
    }
}

struct Pending {
    binding: Binding,
    expires: Instant,
    ceremony: Ceremony,
}

#[derive(Default)]
struct PendingSet(BTreeMap<String, Pending>);

impl PendingSet {
    fn remove_expired(&mut self, now: Instant) {
        self.0.retain(|_, pending| pending.expires > now);
    }

    fn insert(&mut self, binding: Binding, ceremony: Ceremony, now: Instant) -> Result<String> {
        self.remove_expired(now);
        ensure!(
            self.0.len() < MAX_ATTEMPTS
                && self
                    .0
                    .values()
                    .filter(|pending| pending.binding == binding)
                    .count()
                    < MAX_BOUND_ATTEMPTS,
            "Too many pending passkey requests."
        );
        let mut bytes = [0u8; 32];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("Could not start passkey request."))?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        ensure!(
            !self.0.contains_key(&id),
            "Could not start passkey request."
        );
        self.0.insert(
            id.clone(),
            Pending {
                binding,
                expires: now + TTL,
                ceremony,
            },
        );
        Ok(id)
    }

    fn take(
        &mut self,
        attempt: &str,
        binding: Binding,
        purpose: Purpose,
        now: Instant,
    ) -> Result<Ceremony> {
        self.remove_expired(now);
        ensure!(
            attempt.len() == 64
                && self
                    .0
                    .get(attempt)
                    .is_some_and(|pending| pending.binding == binding
                        && pending.ceremony.purpose() == purpose),
            "Passkey request is invalid or expired."
        );
        Ok(self
            .0
            .remove(attempt)
            .context("Passkey request is invalid or expired.")?
            .ceremony)
    }
}

pub(super) struct OwnerPasskeys {
    engine: Webauthn,
    attempts: Mutex<PendingSet>,
}

impl OwnerPasskeys {
    /// Only the configured public origin, never Host or forwarding headers.
    /// Enforce HTTPS and exact hostname RP ID; tests use HTTPS localhost.
    pub(super) fn new(configured_origin: &str) -> Result<Self> {
        let origin = Url::parse(configured_origin).context("Invalid passkey origin.")?;
        ensure!(
            origin.scheme() == "https"
                && origin.username().is_empty()
                && origin.password().is_none()
                && origin.path() == "/"
                && origin.query().is_none()
                && origin.fragment().is_none()
                && origin.origin().ascii_serialization() == configured_origin,
            "Use a canonical HTTPS passkey origin without a path."
        );
        let host = origin
            .domain()
            .context("Passkeys require a DNS host such as localhost.")?;
        let engine = WebauthnBuilder::new(host, &origin)?
            .rp_name("Lauren")
            .timeout(TTL)
            .build()?;
        Ok(Self {
            engine,
            attempts: Mutex::new(PendingSet::default()),
        })
    }

    fn store_options(
        &self,
        binding: Binding,
        ceremony: Ceremony,
        public_key: Value,
    ) -> Result<Options> {
        let attempt = self
            .attempts
            .lock()
            .map_err(|_| anyhow::anyhow!("Passkeys are unavailable."))?
            .insert(binding, ceremony, Instant::now())?;
        Ok(Options {
            attempt,
            public_key,
        })
    }

    fn consume(&self, attempt: &str, binding: Binding, purpose: Purpose) -> Result<Ceremony> {
        self.attempts
            .lock()
            .map_err(|_| anyhow::anyhow!("Passkeys are unavailable."))?
            .take(attempt, binding, purpose, Instant::now())
    }

    /// Require a live owner session and fresh password step-up before calling.
    pub(super) fn start_registration(
        &self,
        binding: Binding,
        owner: Uuid,
        display_name: &str,
        existing: &[StoredPasskey],
    ) -> Result<Options> {
        ensure!(
            matches!(binding, Binding::Enrollment(_))
                && !owner.is_nil()
                && !display_name.is_empty()
                && display_name.len() <= 128
                && !display_name.chars().any(char::is_control)
                && existing.len() < MAX_CREDENTIALS
                && existing.iter().all(|key| key.owner == owner),
            "Invalid owner passkey enrollment."
        );
        let excluded = existing
            .iter()
            .map(|key| key.credential.cred_id().clone())
            .collect();
        let (options, state) = self.engine.start_passkey_registration(
            owner,
            display_name,
            display_name,
            Some(excluded),
        )?;
        let mut options = public_key(serde_json::to_value(options)?)?;
        let selection = options
            .get_mut("authenticatorSelection")
            .and_then(Value::as_object_mut)
            .context("Invalid passkey creation options.")?;
        // This browser option is not proof that the created credential is discoverable.
        selection.remove("authenticatorAttachment");
        selection.insert("residentKey".into(), json!("required"));
        selection.insert("requireResidentKey".into(), json!(true));
        selection.insert("userVerification".into(), json!("required"));
        self.store_options(binding, Ceremony::Registration { owner, state }, options)
    }

    /// Verify registration and begin a no-credential-ID activation. The
    /// candidate stays in memory and cannot sign in before activation.
    pub(super) fn finish_registration(
        &self,
        attempt: &str,
        binding: Binding,
        response: &RegisterPublicKeyCredential,
    ) -> Result<Options> {
        let Ceremony::Registration { owner, state } =
            self.consume(attempt, binding, Purpose::Registration)?
        else {
            anyhow::bail!("Passkey request is invalid or expired.");
        };
        let credential = self.engine.finish_passkey_registration(response, &state)?;
        let (state, options) = self.discoverable()?;
        self.store_options(
            binding,
            Ceremony::Activation {
                candidate: Box::new(StoredPasskey { owner, credential }),
                state,
            },
            options,
        )
    }

    pub(super) fn finish_activation(
        &self,
        attempt: &str,
        binding: Binding,
        assertion: &PublicKeyCredential,
    ) -> Result<StoredPasskey> {
        let Ceremony::Activation { candidate, state } =
            self.consume(attempt, binding, Purpose::Activation)?
        else {
            anyhow::bail!("Passkey request is invalid or expired.");
        };
        self.verify(state, *candidate, assertion)
    }

    pub(super) fn start_sign_in(&self, binding: Binding) -> Result<Options> {
        ensure!(
            matches!(binding, Binding::SignIn(_)),
            "Invalid passkey sign-in."
        );
        let (state, options) = self.discoverable()?;
        self.store_options(binding, Ceremony::SignIn(state), options)
    }

    /// Lookup must return the active persisted credential. After verification,
    /// atomically re-check owner/credential state and commit the returned
    /// credential update together with session issuance.
    pub(super) fn finish_sign_in(
        &self,
        attempt: &str,
        binding: Binding,
        owner: Uuid,
        assertion: &PublicKeyCredential,
        lookup: impl FnOnce(&[u8]) -> Result<Option<StoredPasskey>>,
    ) -> Result<StoredPasskey> {
        let Ceremony::SignIn(state) = self.consume(attempt, binding, Purpose::SignIn)? else {
            anyhow::bail!("Passkey request is invalid or expired.");
        };
        let (identified, credential_id) = self
            .engine
            .identify_discoverable_authentication(assertion)?;
        ensure!(
            !owner.is_nil() && identified == owner,
            "Passkey sign-in failed."
        );
        let credential = lookup(credential_id)?.context("Passkey sign-in failed.")?;
        ensure!(credential.owner == owner, "Passkey sign-in failed.");
        self.verify(state, credential, assertion)
    }

    fn discoverable(&self) -> Result<(DiscoverableAuthentication, Value)> {
        let (options, state) = self.engine.start_discoverable_authentication()?;
        let options = public_key(serde_json::to_value(options)?)?;
        ensure!(
            options
                .get("allowCredentials")
                .is_none_or(|list| list.as_array().is_some_and(Vec::is_empty))
                && options["userVerification"] == "required",
            "Invalid discoverable passkey options."
        );
        // Drop the library's top-level conditional mediation; this is an
        // explicit-button ceremony, not username-field autofill.
        Ok((state, options))
    }

    fn verify(
        &self,
        state: DiscoverableAuthentication,
        mut key: StoredPasskey,
        assertion: &PublicKeyCredential,
    ) -> Result<StoredPasskey> {
        let (owner, id) = self
            .engine
            .identify_discoverable_authentication(assertion)?;
        ensure!(
            owner == key.owner() && id == key.credential_id(),
            "Passkey sign-in failed."
        );
        let discoverable = DiscoverableKey::from(&key.credential);
        let result =
            self.engine
                .finish_discoverable_authentication_v2(assertion, state, &discoverable)?;
        ensure!(result.user_verified(), "Passkey sign-in failed.");
        ensure!(
            key.credential.update_credential(&result).is_some(),
            "Passkey sign-in failed."
        );
        Ok(key)
    }
}

fn public_key(mut options: Value) -> Result<Value> {
    let field = options["publicKey"].take();
    ensure!(field.is_object(), "Invalid WebAuthn options.");
    Ok(field)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> OwnerPasskeys {
        OwnerPasskeys::new("https://localhost:7443").unwrap()
    }

    #[test]
    fn pinned_origin_and_resident_user_verified_options() {
        for origin in [
            "http://localhost",
            "https://127.0.0.1:7443",
            "https://localhost:7443/path",
            "https://user@localhost:7443",
            "https://localhost:7443/",
            "https://localhost:7443?foo=1",
        ] {
            assert!(OwnerPasskeys::new(origin).is_err(), "{origin}");
        }
        let engine = engine();
        let enrollment = engine
            .start_registration(Binding::Enrollment([1; 32]), Uuid::new_v4(), "Owner", &[])
            .unwrap();
        assert_eq!(enrollment.public_key["rp"]["id"], "localhost");
        assert_eq!(enrollment.public_key["attestation"], "none");
        assert_eq!(
            enrollment.public_key["authenticatorSelection"]["residentKey"],
            "required"
        );
        assert_eq!(
            enrollment.public_key["authenticatorSelection"]["requireResidentKey"],
            true
        );
        assert_eq!(
            enrollment.public_key["authenticatorSelection"]["userVerification"],
            "required"
        );
        let login = engine.start_sign_in(Binding::SignIn([2; 32])).unwrap();
        assert_eq!(login.public_key["rpId"], "localhost");
        assert_eq!(login.public_key["userVerification"], "required");
        assert!(
            login
                .public_key
                .get("allowCredentials")
                .is_none_or(|value| value.as_array().is_some_and(Vec::is_empty))
        );
        assert!(login.public_key.get("mediation").is_none());
        assert_ne!(
            enrollment.public_key["challenge"],
            login.public_key["challenge"]
        );
    }

    #[test]
    fn challenges_are_bound_one_use_and_bounded_by_ttl() {
        let engine = engine();
        let a = Binding::SignIn([10; 32]);
        let b = Binding::SignIn([11; 32]);
        let options = engine.start_sign_in(a).unwrap();
        assert!(
            engine
                .consume(&options.attempt, b, Purpose::SignIn)
                .is_err()
        );
        assert!(
            engine
                .consume(&options.attempt, a, Purpose::Activation)
                .is_err()
        );
        assert!(engine.consume(&options.attempt, a, Purpose::SignIn).is_ok());
        assert!(
            engine
                .consume(&options.attempt, a, Purpose::SignIn)
                .is_err()
        );
        assert!(engine.start_sign_in(Binding::Enrollment([10; 32])).is_err());
        let options = engine.start_sign_in(a).unwrap();
        let at = Instant::now() + TTL;
        assert!(
            engine
                .attempts
                .lock()
                .unwrap()
                .take(&options.attempt, a, Purpose::SignIn, at)
                .is_err()
        );
        assert!(engine.start_sign_in(a).is_ok());
        assert!(engine.start_sign_in(a).is_ok());
        assert!(engine.start_sign_in(a).is_err());
        for num in 2..=31 {
            assert!(
                engine
                    .start_sign_in(Binding::SignIn([num + 20; 32]))
                    .is_ok()
            );
        }
        assert!(engine.start_sign_in(b).is_err());
    }
}
