use lauren::{
    stream::{Decoder, Frame},
    vault::Vault,
};

#[test]
fn fragmented_stream_delivers_text_before_completion() {
    let mut s = Decoder::openai();
    assert!(
        s.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"he")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        s.push(b"llo\"}}]}\r\n\r\n").unwrap(),
        vec![Frame::Delta("hello".into())]
    );
    assert!(!s.complete());
    assert_eq!(s.push(b"data: [DONE]\n\n").unwrap(), vec![Frame::Done]);
    assert!(s.complete());
}
#[test]
fn encrypted_vault_roundtrip_and_wrong_password_rejection() {
    let mut v = Vault::default();
    v.set("personal", "DEMO_KEY", "dummy-secret-for-test")
        .unwrap();
    let bytes = v.seal(b"test unlock passphrase").unwrap();
    assert!(!bytes.windows(21).any(|w| w == b"dummy-secret-for-test"));
    assert!(Vault::open(&bytes, b"wrong password").is_err());
    let loaded = Vault::open(&bytes, b"test unlock passphrase").unwrap();
    assert_eq!(
        loaded.get("personal", "DEMO_KEY"),
        Some("dummy-secret-for-test")
    );
    assert!(loaded.get("other", "DEMO_KEY").is_none());
}

#[test]
fn anthropic_delta_and_terminator() {
    let mut decoder = Decoder::anthropic();
    let frames = decoder.push(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"abc\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n").unwrap();
    assert_eq!(frames, vec![Frame::Delta("abc".into()), Frame::Done]);
}

#[test]
fn partial_stream_error_does_not_mark_completion() {
    let mut decoder = Decoder::openai();
    assert!(
        decoder
            .push(b"data: {\"error\":{\"message\":\"private error\"}}\n\n")
            .is_err()
    );
    assert!(!decoder.complete());
}

#[test]
fn vault_file_update_preserves_entries_and_detects_tampering() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secrets.vault");
    let pass = b"sufficient test passphrase";
    Vault::update(&path, pass, |vault| {
        vault.set("a", "KEY", "first-test-secret")
    })
    .unwrap();
    Vault::update(&path, pass, |vault| {
        vault.set("b", "KEY", "second-test-secret")
    })
    .unwrap();
    let vault = Vault::read(&path, pass).unwrap();
    assert_eq!(vault.get("a", "KEY"), Some("first-test-secret"));
    assert_eq!(vault.get("b", "KEY"), Some("second-test-secret"));
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(Vault::open(&bytes, pass).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
