//! RFC 6238 using the interoperable authenticator defaults: HMAC-SHA1,
//! 30-second steps, and six decimal digits. SHA1 here is not a password hash.
use anyhow::{Result, ensure};
use ring::{aead, hmac};
use std::path::Path;
use zeroize::Zeroizing;

const SEED_BYTES: usize = 20;
const STEP_SECONDS: i64 = 30;
const NONCE_BYTES: usize = 12;
const SEALED_BYTES: usize = 1 + NONCE_BYTES + SEED_BYTES + 16;
const VERSION: u8 = 1;

pub(crate) struct TotpKey(aead::LessSafeKey);

impl TotpKey {
    #[allow(dead_code)] // Activated by the transport only when its route is ready.
    pub(crate) fn from_file(path: &Path) -> Result<Self> {
        let material = Zeroizing::new(super::read_private_hex_secret(path)?);
        Self::from_bytes(&material)
    }

    fn from_bytes(material: &[u8; 32]) -> Result<Self> {
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, material)
            .map_err(|_| anyhow::anyhow!("Invalid owner MFA key."))?;
        Ok(Self(aead::LessSafeKey::new(key)))
    }

    pub(super) fn seal(&self, seed: &[u8; SEED_BYTES], context: &[u8]) -> Result<Vec<u8>> {
        let nonce = super::random::<NONCE_BYTES>()?;
        let mut ciphertext = Zeroizing::new(seed.to_vec());
        self.0
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(context),
                &mut *ciphertext,
            )
            .map_err(|_| anyhow::anyhow!("Cannot seal owner MFA seed."))?;
        Ok([&[VERSION], &nonce[..], &ciphertext[..]].concat())
    }

    pub(super) fn open(
        &self,
        sealed: &[u8],
        context: &[u8],
    ) -> Result<Zeroizing<[u8; SEED_BYTES]>> {
        ensure!(
            sealed.len() == SEALED_BYTES && sealed[0] == VERSION,
            "Invalid owner MFA envelope."
        );
        let nonce = aead::Nonce::try_assume_unique_for_key(&sealed[1..1 + NONCE_BYTES])
            .map_err(|_| anyhow::anyhow!("Invalid owner MFA envelope."))?;
        let mut ciphertext = Zeroizing::new(sealed[1 + NONCE_BYTES..].to_vec());
        let seed = self
            .0
            .open_in_place(nonce, aead::Aad::from(context), &mut ciphertext)
            .map_err(|_| anyhow::anyhow!("Cannot open owner MFA seed."))?;
        ensure!(seed.len() == SEED_BYTES, "Invalid owner MFA seed.");
        let mut result = Zeroizing::new([0; SEED_BYTES]);
        result.copy_from_slice(seed);
        Ok(result)
    }
}

pub(super) fn new_seed() -> Result<Zeroizing<[u8; SEED_BYTES]>> {
    Ok(Zeroizing::new(super::random::<SEED_BYTES>()?))
}

pub(super) fn base32(seed: &[u8; SEED_BYTES]) -> Zeroizing<String> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut output = Zeroizing::new(String::with_capacity(32));
    // Enrollment seeds are always 20 bytes, an exact multiple of 5.
    for bytes in seed.as_chunks::<5>().0 {
        let mut chunk = 0u64;
        for byte in bytes {
            chunk = (chunk << 8) | u64::from(*byte);
        }
        for shift in (0..=35).rev().step_by(5) {
            output.push(ALPHABET[((chunk >> shift) & 31) as usize] as char);
        }
    }
    output
}

fn hotp(seed: &[u8], counter: u64, digits: u32, algorithm: hmac::Algorithm) -> u32 {
    let key = hmac::Key::new(algorithm, seed);
    let tag = hmac::sign(&key, &counter.to_be_bytes());
    let hash = tag.as_ref();
    let offset = usize::from(hash[hash.len() - 1] & 0x0f);
    let truncated = u32::from_be_bytes(hash[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
    truncated % 10u32.pow(digits)
}

pub(super) fn matching_step(
    seed: &[u8; SEED_BYTES],
    code: &str,
    now: i64,
    last_step: Option<i64>,
) -> Option<i64> {
    if code.len() != 6 || !code.as_bytes().iter().all(u8::is_ascii_digit) || now < 0 {
        return None;
    }
    let wanted = code.parse::<u32>().ok()?;
    let current = now / STEP_SECONDS;
    let mut result = None;
    // Accept the local clock and ±one step; verify the whole bounded window.
    // If two steps have the same 6 digits, save the newest match to prevent
    // reusing those digits with an earlier counter in the same window.
    for candidate in current.saturating_sub(1).max(0)..=current + 1 {
        let expected = hotp(
            seed,
            candidate as u64,
            6,
            hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        );
        if ((wanted ^ expected) == 0) & last_step.is_none_or(|last| candidate > last) {
            result = Some(candidate);
        }
    }
    result
}

#[cfg(test)]
pub(super) fn test_code(sealed: &[u8], key: &TotpKey, context: &[u8], epoch: i64) -> String {
    let seed = key.open(sealed, context).unwrap();
    format!(
        "{:06}",
        hotp(
            &*seed,
            (epoch / STEP_SECONDS) as u64,
            6,
            hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const SEED: &[u8; 20] = b"12345678901234567890";

    #[test]
    fn rfc_6238_appendix_b_and_six_digit_truncation() {
        let times = [
            59u64,
            1_111_111_109,
            1_111_111_111,
            1_234_567_890,
            2_000_000_000,
            20_000_000_000,
        ];
        let expected = [
            94_287_082, 7_081_804, 14_050_471, 89_005_924, 69_279_037, 65_353_130,
        ];
        for (time, code) in times.into_iter().zip(expected) {
            assert_eq!(
                hotp(SEED, time / 30, 8, hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY),
                code
            );
        }
        assert_eq!(matching_step(SEED, "287082", 59, None), Some(1));
        assert_eq!(matching_step(SEED, "287082", 60, None), Some(1));
        assert_eq!(matching_step(SEED, "287082", 59, Some(1)), None);
        assert_eq!(matching_step(SEED, "287082", 90, None), None);
        assert_eq!(matching_step(SEED, "94287082", 59, None), None);
        assert_eq!(matching_step(SEED, "28708x", 59, None), None);
        assert_eq!(&*base32(SEED), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn seed_envelope_is_randomized_authenticated_and_domain_bound() {
        let key = TotpKey::from_bytes(&[1u8; 32]).unwrap();
        let foreign_key = TotpKey::from_bytes(&[2u8; 32]).unwrap();
        let enc = key.seal(SEED, b"pending").unwrap();
        assert_ne!(enc, key.seal(SEED, b"pending").unwrap());
        assert!(!enc.windows(SEED.len()).any(|w| w == SEED));
        assert_eq!(&*key.open(&enc, b"pending").unwrap(), SEED);
        assert!(key.open(&enc, b"active").is_err());
        assert!(foreign_key.open(&enc, b"pending").is_err());
        let mut enc = enc;
        enc[20] ^= 1;
        assert!(key.open(&enc, b"pending").is_err());
    }
}
