mod actions;
mod backup;
mod daemon;
mod doctor;
mod history;
mod mcp;
mod profile_state;
mod reconnect;
#[cfg(feature = "tui")]
mod setup;
mod telegram_poll;
mod telegram_receipts;
mod voice;
mod whatsapp;

use anyhow::{Context, Result, bail, ensure};
use lauren::config::Config;
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

const EXAMPLE: &str = include_str!("../lauren.example.toml");

fn summary(config: &Config) {
    for (name, p) in &config.profiles {
        println!(
            "{name}: {} / {} (Slack: {}, Telegram: {}, WhatsApp: {}, System One: {})",
            p.provider,
            p.model,
            p.slack.is_some(),
            p.telegram.is_some(),
            p.whatsapp.is_some(),
            p.hooks.system_one.as_ref().is_some_and(|s| s.enabled)
        );
    }
}
fn edit(path: &Path) -> Result<()> {
    let editor = std::env::var_os("VISUAL")
        .or_else(|| std::env::var_os("EDITOR"))
        .unwrap_or_else(|| OsString::from("vi"));
    ensure!(
        Command::new(editor).arg(path).status()?.success(),
        "editor failed"
    );
    Config::load(path)?;
    println!("Settings valid. Restart the daemon to apply.");
    Ok(())
}
async fn ask(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let name = args
        .next()
        .and_then(|s| s.into_string().ok())
        .context("profile required")?;
    let mut path = PathBuf::from("lauren.toml");
    let mut jsonl = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--config") => path = args.next().context("config path required")?.into(),
            Some("--output") => {
                jsonl = match args.next().as_deref().and_then(|s| s.to_str()) {
                    Some("text") => false,
                    Some("jsonl") => true,
                    _ => bail!("use text or jsonl"),
                }
            }
            _ => bail!(
                "usage: lauren ask PROFILE [--config PATH] [--output text|jsonl] < prompt.txt"
            ),
        }
    }
    let config = Config::load(&path)?;
    let profile = config.profiles.get(&name).context("unknown profile")?;
    let provider = &config.providers[&profile.provider];
    config.unlock(&path, true)?;
    let mut prompt = String::new();
    io::stdin().take(16_385).read_to_string(&mut prompt)?;
    ensure!(
        !prompt.trim().is_empty() && prompt.len() <= 16_384,
        "prompt must be 1–16384 bytes"
    );
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let mut out = io::stdout().lock();
    let mut emit = |kind: &str, text: &str| -> Result<()> {
        if jsonl {
            let record = if kind == "delta" {
                serde_json::json!({"type":kind,"text":text})
            } else {
                serde_json::json!({"type":kind})
            };
            writeln!(out, "{record}")?;
        } else if kind == "delta" {
            write!(out, "{text}")?;
        } else if kind == "done" {
            writeln!(out)?;
        }
        out.flush()?;
        Ok(())
    };
    let result = async {
        if profile
            .hooks
            .ignore_prefixes
            .iter()
            .any(|p| prompt.trim().starts_with(p))
        {
            bail!("turn ignored by profile");
        }
        if let Some(settings) = &profile.hooks.system_one
            && let Some(message) =
                lauren::provider::decision(&client, &name, settings, prompt.trim())
                    .await?
                    .rejection()
        {
            bail!("{message}");
        }
        lauren::provider::stream_answer(
            &client,
            &name,
            provider,
            profile,
            &Vec::new(),
            prompt.trim(),
            |text| emit("delta", text),
        )
        .await
    }
    .await;
    match result {
        Ok(()) => emit("done", ""),
        Err(e) => {
            emit("error", "")?;
            Err(e)
        }
    }
}

fn vault_admin(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    use lauren::vault::{Vault, passphrase};
    use zeroize::Zeroizing;
    let method = args
        .next()
        .and_then(|s| s.into_string().ok())
        .context("vault action required")?;
    let profile = args
        .next()
        .and_then(|s| s.into_string().ok())
        .context("profile required")?;
    let key = args
        .next()
        .and_then(|s| s.into_string().ok())
        .context("key reference required")?;
    let path = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("lauren.toml"));
    ensure!(
        args.next().is_none(),
        "usage: lauren vault set|remove PROFILE KEY_REF [settings.toml]"
    );
    let cfg = Config::load(&path)?;
    ensure!(cfg.profiles.contains_key(&profile), "unknown profile");
    ensure!(
        !key.is_empty()
            && key
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_'),
        "invalid key reference"
    );
    let storage = cfg
        .vault_path(&path)
        .context("configure [vault] path in TOML first")?;
    let pass = passphrase(true)?;
    match method.as_str() {
        "set" => {
            let value = Zeroizing::new(rpassword::prompt_password("Secret value: ")?);
            Vault::update(&storage, pass.as_bytes(), |v| v.set(&profile, &key, &value))?;
        }
        "remove" => Vault::update(&storage, pass.as_bytes(), |v| {
            ensure!(v.remove(&profile, &key), "no such vault entry");
            Ok(())
        })?,
        _ => bail!("use vault set or vault remove"),
    }
    println!("Vault updated. Restart the daemon to reload.");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next().unwrap_or_else(|| OsString::from("help"));
    if command == "state" {
        return profile_state::run(args);
    }
    if command == "voice" {
        return voice::run(args).await;
    }
    if command == "ask" {
        return ask(args).await;
    }
    if command == "whatsapp-pair" {
        let profile = args
            .next()
            .and_then(|v| v.into_string().ok())
            .context("profile required")?;
        let path = args
            .next()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("lauren.toml"))
            .canonicalize()?;
        ensure!(
            args.next().is_none(),
            "usage: lauren whatsapp-pair PROFILE [settings.toml]"
        );
        let settings = Config::load(&path)?;
        let config = settings
            .profiles
            .get(&profile)
            .and_then(|p| p.whatsapp.as_ref())
            .context("configure WhatsApp for this profile first")?;
        return whatsapp::pair(
            path.parent().context("missing settings directory")?,
            &profile,
            config,
        )
        .await;
    }
    if command == "vault" {
        return vault_admin(args);
    }
    if command == "backup" || command == "restore" {
        let source: PathBuf = args.next().context("source path required")?.into();
        let destination: PathBuf = args.next().context("destination parent required")?.into();
        ensure!(
            args.next().is_none(),
            "usage: lauren backup|restore SOURCE DESTINATION_PARENT"
        );
        let path = if command == "backup" {
            backup::backup(&source, &destination)?
        } else {
            backup::restore(&source, &destination)?
        };
        println!("{}", path.display());
        return Ok(());
    }
    let path = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("lauren.toml"));
    ensure!(
        args.next().is_none(),
        "usage: lauren <command> [settings.toml]"
    );
    match command.to_str().context("invalid command")? {
        "init" => {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(&path)?.write_all(EXAMPLE.as_bytes())?;
            println!("Wrote {}", path.display());
        }
        "doctor" => doctor::run(&path)?,
        "check" => {
            Config::load(&path)?;
            println!("Settings valid.");
        }
        "profiles" => summary(&Config::load(&path)?),
        "edit" => edit(&path)?,
        #[cfg(feature = "tui")]
        "tui" | "setup" => setup::run(&path).await?,
        #[cfg(not(feature = "tui"))]
        "tui" | "setup" => bail!("this Lauren build was compiled without the TUI feature"),
        "run" => {
            let cfg = Config::load(&path)?;
            cfg.unlock(&path, io::stdin().is_terminal())?;
            daemon::run(cfg, &path).await?;
        }
        "version" | "--version" => println!("lauren {}", env!("CARGO_PKG_VERSION")),
        "help" | "--help" => {
            println!(
                "lauren <init|check|doctor|profiles|edit|tui|setup|run|ask|voice|vault|state|backup|restore|whatsapp-pair|version> [settings.toml]"
            )
        }
        _ => bail!("unknown command; run lauren help"),
    }
    Ok(())
}
