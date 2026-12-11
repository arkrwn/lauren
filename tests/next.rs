mod common;

use lauren::{
    stream::{Decoder, Frame},
    vault::Vault,
};

#[test]
fn fragmented_stream_delivers_text_before_completion() {
    common::stable_umask();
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
    common::stable_umask();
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
    common::stable_umask();
    let mut decoder = Decoder::anthropic();
    let frames = decoder.push(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"abc\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n").unwrap();
    assert_eq!(frames, vec![Frame::Delta("abc".into()), Frame::Done]);
}

#[test]
fn partial_stream_error_does_not_mark_completion() {
    common::stable_umask();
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
    common::stable_umask();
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

#[test]
fn records_only_reported_tokens_across_provider_stream_dialects() {
    common::stable_umask();
    let mut openai = Decoder::openai();
    assert_eq!(openai.usage().input_tokens, None);
    openai
        .push(
            b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":51,\"completion_tokens\":12}}\n\n",
        )
        .unwrap();
    assert_eq!(openai.usage().input_tokens, Some(51));
    assert_eq!(openai.usage().output_tokens, Some(12));
    let mut anthropic = Decoder::anthropic();
    anthropic.push(b"data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":17,\"output_tokens\":0}}}\n\n").unwrap();
    anthropic
        .push(b"data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n\n")
        .unwrap();
    assert_eq!(anthropic.usage().input_tokens, Some(17));
    assert_eq!(anthropic.usage().output_tokens, Some(7));
    anthropic
        .push(b"data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":-1}}\n\n")
        .unwrap();
    assert_eq!(anthropic.usage().output_tokens, Some(7));
}
