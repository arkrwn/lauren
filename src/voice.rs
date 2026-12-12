use anyhow::{Context, Result, bail, ensure};
use lauren::{
    config::{Config, Profile, Provider, SpeechSettings, credential, endpoint},
    provider::{ModelTurn, decision},
};
use reqwest::{Client, RequestBuilder, Response, Url};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const MAX_AUDIO: usize = 16 * 1024 * 1024;
const MAX_TEXT: usize = 16_384;

struct Speech<'a> {
    settings: &'a SpeechSettings,
    auth: Option<zeroize::Zeroizing<String>>,
    base: Url,
    client: Client,
}

impl Speech<'_> {
    fn post(&self, suffix: &str) -> RequestBuilder {
        let mut url = self.base.clone();
        url.set_path(&format!(
            "{}/{}",
            self.base.path().trim_end_matches('/'),
            suffix
        ));
        let request = self.client.post(url);
        if let Some(key) = &self.auth {
            request.bearer_auth(key.as_str())
        } else {
            request
        }
    }

    async fn transcribe(&self, input: &Path) -> Result<String> {
        let mut audio = Vec::new();
        let file = File::open(input).context("cannot open WAV input")?;
        ensure!(
            file.metadata()?.is_file(),
            "audio input must be a regular WAV file"
        );
        file.take(MAX_AUDIO as u64 + 1).read_to_end(&mut audio)?;
        ensure!(
            audio.len() <= MAX_AUDIO && wave(&audio),
            "expected a WAV file up to 16 MiB"
        );

        self.transcribe_wav(audio).await
    }

    async fn transcribe_wav(&self, audio: Vec<u8>) -> Result<String> {
        ensure!(
            audio.len() <= MAX_AUDIO && wave(&audio),
            "Expected WAV audio."
        );
        let mut random = [0; 16];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| anyhow::anyhow!("speech entropy unavailable"))?;
        let boundary = random
            .iter()
            .map(|value| format!("{value:02x}"))
            .collect::<String>();
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"input.wav\"\r\nContent-Type: audio/wav\r\n\r\n",
            self.settings.stt_model
        ).into_bytes();
        body.extend(audio);
        body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        let response = self
            .post("audio/transcriptions")
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("transcription request failed"))?;
        let raw = read(response, MAX_TEXT * 4).await?;
        let doc: Value = serde_json::from_slice(&raw)
            .map_err(|_| anyhow::anyhow!("invalid transcription response"))?;
        let text = doc["text"]
            .as_str()
            .context("transcription omitted text")?
            .trim();
        ensure!(
            !text.is_empty() && text.len() <= MAX_TEXT,
            "transcription is empty or too large"
        );
        Ok(text.into())
    }

    async fn synthesize_wav(&self, text: &str) -> Result<Vec<u8>> {
        ensure!(
            !text.trim().is_empty() && text.len() <= MAX_TEXT,
            "speech input must be 1 to 16384 bytes"
        );
        let response = self
            .post("audio/speech")
            .json(&json!({
                "input": text, "model": self.settings.tts_model, "voice": self.settings.voice,
                "response_format": "wav"
            }))
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("speech request failed"))?;
        let audio = read(response, MAX_AUDIO).await?;
        ensure!(wave(&audio), "speech service did not return WAV audio");
        Ok(audio)
    }

    async fn speak(&self, text: &str, output: &Path) -> Result<()> {
        let audio = self.synthesize_wav(text).await?;
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&audio)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(output)
            .map_err(|error| error.error)
            .context("cannot save WAV output")?;
        Ok(())
    }
}

pub(crate) enum PortalSpeechReply {
    Transcript(String),
    Audio(Vec<u8>),
}

pub(crate) async fn portal_speech(
    path: PathBuf,
    transcribe: bool,
    body: Value,
) -> Result<PortalSpeechReply> {
    use crate::settings_store as store;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use zeroize::Zeroizing;
    let name = body["name"]
        .as_str()
        .filter(|v| store::name_valid(v))
        .context("Choose a profile.")?
        .to_owned();
    let expected = body["revision"]
        .as_str()
        .context("Reload voice settings.")?
        .to_owned();
    ensure!(
        body.get("passphrase").is_none(),
        "Configure voice access in Settings → Vault."
    );
    let (settings, auth) = tokio::task::spawn_blocking(move || -> Result<_> {
        let (revision, cfg) = store::snapshot(&path)?;
        if revision != expected {
            return Err(store::Stale.into());
        }
        let settings = cfg
            .profiles
            .get(&name)
            .and_then(|profile| profile.speech.clone())
            .context("Live Mode is disabled for this profile.")?;
        let auth = settings
            .api_key_env
            .as_ref()
            .map(|reference| -> Result<_> {
                if let Some(file) = cfg.vault_path(&path) {
                    let access = crate::portal::provider_access::passphrase(&path)
                        .context("Enable model and voice access in Settings → Vault.")?;
                    let vault = lauren::vault::Vault::read(&file, access.as_bytes())
                        .context("Open Settings → Vault to check voice access.")?;
                    Ok(Zeroizing::new(
                        vault
                            .get(&name, reference)
                            .context("Save the speech credential in Vault.")?
                            .to_owned(),
                    ))
                } else {
                    Ok(Zeroizing::new(
                        lauren::config::secret(reference)
                            .context("Save the speech credential in Vault.")?,
                    ))
                }
            })
            .transpose()?;
        Ok((settings, auth))
    })
    .await??;
    let backend = Speech {
        settings: &settings,
        auth,
        base: endpoint(&settings.base_url)?,
        client: Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(25))
            .build()?,
    };
    if transcribe {
        let encoded = body["wav"].as_str().context("WAV recording is required.")?;
        ensure!(
            encoded.len() <= 2_800_000,
            "Recording exceeds the voice limit."
        );
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| anyhow::anyhow!("Invalid WAV encoding."))?;
        ensure!(
            bytes.len() <= 2_000_000 && wave(&bytes),
            "Invalid WAV recording."
        );
        let result = backend
            .transcribe_wav(bytes)
            .await
            .context("Speech provider could not transcribe this recording.")?;
        Ok(PortalSpeechReply::Transcript(result))
    } else {
        let text = body["text"].as_str().context("Speech text is required.")?;
        let bytes = backend
            .synthesize_wav(text)
            .await
            .context("Speech provider could not read this reply.")?;
        Ok(PortalSpeechReply::Audio(bytes))
    }
}

fn wave(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE")
}

async fn read(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        response.status().is_success(),
        "speech service rejected request"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("speech response interrupted"))?
    {
        ensure!(
            body.len().saturating_add(chunk.len()) <= limit,
            "speech response too large"
        );
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn talk(
    backend: &Speech<'_>,
    profile: &str,
    settings: &Profile,
    providers: &std::collections::BTreeMap<String, Provider>,
    input: &Path,
    output: &Path,
) -> Result<()> {
    let text = backend.transcribe(input).await?;
    ensure!(
        !settings
            .hooks
            .ignore_prefixes
            .iter()
            .any(|prefix| text.starts_with(prefix)),
        "turn ignored by profile"
    );
    if let Some(hook) = &settings.hooks.system_one
        && let Some(message) = decision(&backend.client, profile, hook, &text)
            .await?
            .rejection()
    {
        bail!("{message}");
    }
    let reply = ModelTurn {
        interactive_portal: false,
        conversation_session: None,
        client: &backend.client,
        profile_name: profile,
        providers,
        profile: settings,
        history: &Vec::new(),
        prompt: &text,
    }
    .answer(|| Ok(true))
    .await?;
    backend.speak(&reply, output).await
}

fn audio_command(name: &str) -> Command {
    let mut command = Command::new(name);
    command.stdin(Stdio::null()).env_clear();
    for variable in ["PATH", "HOME", "TMPDIR", "XDG_RUNTIME_DIR", "PULSE_SERVER"] {
        if let Some(value) = std::env::var_os(variable) {
            command.env(variable, value);
        }
    }
    command
}

async fn live(
    backend: &Speech<'_>,
    profile: &str,
    settings: &Profile,
    providers: &std::collections::BTreeMap<String, Provider>,
) -> Result<()> {
    ensure!(
        io::stdin().is_terminal(),
        "Live Talk requires an interactive terminal"
    );
    loop {
        println!("Press Enter to record five seconds, or type q to quit.");
        let mut control = String::new();
        if io::stdin().read_line(&mut control)? == 0 || control.trim() == "q" {
            return Ok(());
        }
        if !control.trim().is_empty() {
            continue;
        }
        let directory = tempfile::tempdir()?;
        let input = directory.path().join("recording.wav");
        let output = directory.path().join("reply.wav");
        let record = audio_command("rec")
            .args(["-q", "-r", "16000", "-c", "1"])
            .arg(&input)
            .args(["trim", "0", "5"])
            .status()
            .context("cannot start SoX rec")?;
        ensure!(record.success(), "audio recording failed");
        if let Err(error) = talk(backend, profile, settings, providers, &input, &output).await {
            eprintln!("Live Talk turn failed: {error}");
            continue;
        }
        let play = audio_command("play")
            .arg("-q")
            .arg(&output)
            .status()
            .context("cannot start SoX play")?;
        ensure!(play.success(), "audio playback failed");
    }
}

pub(crate) async fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let profile = args
        .next()
        .and_then(|value| value.into_string().ok())
        .context("profile required")?;
    let operation = args
        .next()
        .and_then(|value| value.into_string().ok())
        .context("speech operation required")?;
    ensure!(
        matches!(operation.as_str(), "transcribe" | "speak" | "talk" | "live"),
        "use transcribe, speak, talk, or live"
    );
    let first: Option<PathBuf> = if operation == "live" {
        None
    } else {
        Some(args.next().context("WAV path required")?.into())
    };
    let output: Option<PathBuf> = match operation.as_str() {
        "speak" => first.clone(),
        "talk" => Some(args.next().context("output WAV path required")?.into()),
        _ => None,
    };
    let path = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(crate::bootstrap::default_settings);
    ensure!(args.next().is_none(), "unexpected speech command argument");
    let config = Config::load(&path)?;
    let settings = config.profiles.get(&profile).context("unknown profile")?;
    let speech = settings
        .speech
        .as_ref()
        .context("speech is disabled for this profile")?;
    if let Some(output) = &output {
        ensure!(!output.exists(), "WAV output already exists");
    }
    config.unlock(&path, io::stdin().is_terminal())?;
    let backend = Speech {
        settings: speech,
        auth: speech
            .api_key_env
            .as_deref()
            .map(|key| credential(&profile, key).map(zeroize::Zeroizing::new))
            .transpose()?,
        base: endpoint(&speech.base_url)?,
        client: Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()?,
    };
    let providers = &config.providers;
    match operation.as_str() {
        "transcribe" => println!(
            "{}",
            backend
                .transcribe(first.as_deref().context("input required")?)
                .await?
        ),
        "speak" => {
            let mut text = String::new();
            io::stdin()
                .take(MAX_TEXT as u64 + 1)
                .read_to_string(&mut text)?;
            backend
                .speak(&text, output.as_deref().context("output required")?)
                .await?;
        }
        "talk" => {
            talk(
                &backend,
                &profile,
                settings,
                providers,
                first.as_deref().context("input required")?,
                output.as_deref().context("output required")?,
            )
            .await?
        }
        "live" => live(&backend, &profile, settings, providers).await?,
        _ => unreachable!(),
    }
    Ok(())
}
