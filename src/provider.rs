use crate::config::{Profile, Protocol, Provider, credential, endpoint};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, RequestBuilder, Url};
use serde_json::{Value, json};

pub type History = Vec<(String, String)>;

fn request_parts(
    provider: &Provider,
    profile: &Profile,
    history: &History,
    prompt: &str,
) -> Result<(Url, Value)> {
    let mut messages = Vec::new();
    let (suffix, system) = match provider.protocol {
        Protocol::OpenaiCompatible => {
            messages.push(json!({"role":"system","content":profile.soul}));
            ("chat/completions", None)
        }
        Protocol::AnthropicCompatible => ("messages", Some(profile.soul.as_str())),
    };
    for (user, assistant) in history {
        messages.push(json!({"role":"user","content":user}));
        messages.push(json!({"role":"assistant","content":assistant}));
    }
    messages.push(json!({"role":"user","content":prompt}));
    let mut body =
        json!({"model":profile.model,"messages":messages,"stream":false,"max_tokens":512});
    if let Some(s) = system {
        body["system"] = json!(s);
    }
    let base = endpoint(&provider.base_url)?;
    let mut url = base.clone();
    url.set_path(&format!("{}/{}", base.path().trim_end_matches('/'), suffix));
    Ok((url, body))
}

fn authorize(builder: RequestBuilder, protocol: Protocol, key: Option<String>) -> RequestBuilder {
    let builder = match protocol {
        Protocol::AnthropicCompatible => builder.header("anthropic-version", "2023-06-01"),
        Protocol::OpenaiCompatible => builder,
    };
    match (protocol, key) {
        (Protocol::OpenaiCompatible, Some(key)) => builder.bearer_auth(key),
        (Protocol::AnthropicCompatible, Some(key)) => {
            match reqwest::header::HeaderValue::from_str(&key) {
                Ok(mut header) => {
                    header.set_sensitive(true);
                    builder.header("x-api-key", header)
                }
                Err(_) => builder.header("x-api-key", key),
            }
        }
        (_, None) => builder,
    }
}

pub async fn answer(
    client: &Client,
    profile_name: &str,
    provider: &Provider,
    profile: &Profile,
    history: &History,
    prompt: &str,
) -> Result<String> {
    let (url, body) = request_parts(provider, profile, history, prompt)?;
    let key = profile
        .api_key_env
        .as_deref()
        .map(|name| credential(profile_name, name))
        .transpose()?;
    let res = authorize(client.post(url).json(&body), provider.protocol, key)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("provider request failed"))?;
    let status = res.status();
    ensure!(status.is_success(), "provider returned {status}");
    let result: Value = res.json().await.context("invalid provider response")?;
    let text = match provider.protocol {
        Protocol::OpenaiCompatible => result["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        Protocol::AnthropicCompatible => result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    ensure!(!text.trim().is_empty(), "provider returned no text");
    Ok(text)
}

/// Experimental external policy can veto a turn, never grant permissions.
pub async fn decision(
    client: &Client,
    profile_name: &str,
    settings: &crate::config::SystemOne,
    prompt: &str,
) -> Result<bool> {
    if !settings.enabled {
        return Ok(true);
    }
    let key = credential(profile_name, &settings.token_env)?;
    let response = client
        .post(endpoint(&settings.endpoint)?)
        .bearer_auth(key)
        .json(&json!({"model":settings.model,"event":"before_model","text":prompt}))
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("decision request failed"))?;
    ensure!(
        response.status().is_success(),
        "decision backend unavailable"
    );
    let body: Value = response.json().await.context("invalid decision response")?;
    match body["decision"].as_str() {
        Some("allow") => Ok(true),
        Some("deny" | "review") => Ok(false),
        _ => anyhow::bail!("unknown decision; defaulting to deny"),
    }
}

pub async fn stream_answer(
    client: &Client,
    profile_name: &str,
    provider: &Provider,
    profile: &Profile,
    history: &History,
    prompt: &str,
    mut delta: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    use crate::stream::{Decoder, Frame};
    use futures_util::StreamExt;
    let (url, mut body) = request_parts(provider, profile, history, prompt)?;
    body["stream"] = json!(true);
    let key = profile
        .api_key_env
        .as_deref()
        .map(|name| credential(profile_name, name))
        .transpose()?;
    let response = authorize(client.post(url).json(&body), provider.protocol, key)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("provider connection failed"))?;
    ensure!(
        response.status().is_success(),
        "provider returned {}",
        response.status()
    );
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    ensure!(
        mime.split(';')
            .next()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("text/event-stream")),
        "provider did not return an SSE stream"
    );
    let mut frames = response.bytes_stream();
    let mut decoder = match provider.protocol {
        Protocol::OpenaiCompatible => Decoder::openai(),
        Protocol::AnthropicCompatible => Decoder::anthropic(),
    };
    let mut output_bytes = 0usize;
    while let Some(chunk) = frames.next().await {
        for frame in
            decoder.push(&chunk.map_err(|_| anyhow::anyhow!("provider stream interrupted"))?)?
        {
            match frame {
                Frame::Delta(text) => {
                    output_bytes += text.len();
                    ensure!(
                        output_bytes <= 1024 * 1024,
                        "provider output limit exceeded"
                    );
                    delta(&text)?;
                }
                Frame::Done => {
                    ensure!(output_bytes > 0, "provider returned no text");
                    return Ok(());
                }
            }
        }
    }
    anyhow::bail!("provider stream ended before completion")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_provider_dialects_separate() {
        let mut provider = Provider {
            protocol: Protocol::OpenaiCompatible,
            base_url: "https://example.test/api/v1".into(),
        };
        let profile = Profile {
            provider: "test".into(),
            model: "test-model".into(),
            api_key_env: None,
            soul: "persona".into(),
            stream_replies: false,
            slack: None,
            telegram: None,
            hooks: Default::default(),
        };
        let (url, body) = request_parts(&provider, &profile, &vec![], "hello").unwrap();
        assert_eq!(url.path(), "/api/v1/chat/completions");
        assert_eq!(body["messages"][0]["role"], "system");
        provider.protocol = Protocol::AnthropicCompatible;
        let (url, body) = request_parts(&provider, &profile, &vec![], "hello").unwrap();
        assert_eq!(url.path(), "/api/v1/messages");
        assert_eq!(body["system"], "persona");
        assert_eq!(body["messages"][0]["role"], "user");
    }
}
