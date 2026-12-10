mod terminal_worker;
mod a2a;
mod acp;
mod actions;
mod agent_chat;
mod agent_webhook;
mod backup;
mod bootstrap;
mod chatgpt_plan;
mod cli_help;
mod daemon;
mod doctor;
#[cfg(test)]
mod experimental;
mod handoff;
mod handoff_commands;
mod history;
mod local_chat;
mod local_context;
mod mcp;
mod mcp_legacy;
mod mcp_oauth;
mod mcp_stdio;
mod portal;
mod profile_state;
mod reconnect;
mod settings_store;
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
    let mut path = bootstrap::default_settings();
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
        lauren::provider::ModelTurn {
            interactive_portal: false,
            conversation_session: None,
            client: &client,
            profile_name: &name,
            providers: &config.providers,
            profile,
            history: &Vec::new(),
            prompt: prompt.trim(),
        }
        .stream(|| Ok(true), |text| emit("delta", text))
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
        .unwrap_or_else(bootstrap::default_settings);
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
            let value = lauren::vault::prompt_hidden("Secret value: ")?;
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
    let mut args = std::env::args_os().skip(1).peekable();
    let command = args.next().unwrap_or_else(|| OsString::from("help"));
    if command == "help" {
        return cli_help::show(args.next().as_deref().and_then(|v| v.to_str()));
    }
    if args.peek().is_some_and(|v| v == "--help" || v == "-h") {
        return cli_help::show(command.to_str());
    }
    if matches!(command.to_str(), Some("setup" | "portal" | "settings")) {
        return portal::serve(args, command == "setup").await;
    }
    if command == "__terminal_worker" {
        return terminal_worker::serve(args).await;
    }
    if command == "__portal_gateway" {
        let path = PathBuf::from(args.next().context("Missing portal settings path.")?);
        ensure!(args.next().is_none(), "Unexpected gateway argument.");
        return portal::gateway::worker(path).await;
    }
    if command == "config" {
        return settings_store::cli(args);
    }
    if command == "state" {
        return profile_state::run(args);
    }
    if command == "voice" {
        return voice::run(args).await;
    }
    if command == "webhook" {
        return agent_webhook::run(args).await;
    }
    if command == "acp" {
        return acp::run(args).await;
    }
    if command == "a2a" {
        return a2a::run(args).await;
    }
    if command == "chatgpt-plan" {
        return chatgpt_plan::run(args).await;
    }
    if command == "ask" {
        return ask(args).await;
    }
    if command == "chat" {
        return local_chat::run(args).await;
    }
    if command == "bootstrap" {
        let args = args
            .map(|arg| {
                arg.into_string()
                    .map_err(|_| anyhow::anyhow!("bootstrap directory must be UTF-8"))
            })
            .collect::<Result<Vec<_>>>()?;
        return bootstrap::run(&args);
    }
    if command == "init" && args.peek().is_none() {
        return bootstrap::run(&[]);
    }
    if command == "whatsapp-pair" {
        let profile = args
            .next()
            .and_then(|v| v.into_string().ok())
            .context("profile required")?;
        let path = args
            .next()
            .map(PathBuf::from)
            .unwrap_or_else(bootstrap::default_settings)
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
    let path = match args.next() {
        Some(flag) if flag == "--config" => args.next().context("--config needs a path")?.into(),
        Some(path) => PathBuf::from(path),
        None => bootstrap::default_settings(),
    };
    ensure!(
        args.next().is_none(),
        "unexpected argument; run lauren COMMAND --help"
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
        "run" => {
            let cfg = Config::load(&path)?;
            ensure!(
                cfg.profiles
                    .values()
                    .any(lauren::config::Profile::has_gateway),
                "no chat account configured; use lauren chat for terminal chat, or connect a platform in lauren portal"
            );
            cfg.unlock(&path, io::stdin().is_terminal())?;
            daemon::run(cfg, &path).await?;
        }
        "version" | "--version" => println!("lauren {}", env!("CARGO_PKG_VERSION")),
        "help" | "--help" | "-h" => cli_help::show(None)?,
        _ => bail!("unknown command; run lauren help"),
    }
    Ok(())
}
