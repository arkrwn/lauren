use anyhow::{Context, Result, ensure};
use lauren::config::{Config, WhatsApp, credential};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

pub(crate) fn run(path: &Path) -> Result<()> {
    let path = path.canonicalize().context("settings file unavailable")?;
    let config = Config::load(&path).context("settings validation failed")?;
    let directory = path.parent().context("settings directory unavailable")?;
    println!("Settings: valid");
    if config.vault.is_some() {
        config
            .unlock(&path, std::io::IsTerminal::is_terminal(&std::io::stdin()))
            .map_err(|_| anyhow::anyhow!("vault unlock failed; check the vault and unlock file"))?;
        println!("Vault: unlocked");
    }
    let mut healthy = true;
    for (name, profile) in &config.profiles {
        println!("Profile {name}");
        let mut check = |label: &str, result: Result<()>| {
            if result.is_ok() {
                println!("  {label}: OK");
            } else {
                println!("  {label}: check configuration or local state");
                healthy = false;
            }
        };
        if let Some(key) = &profile.api_key_env {
            check("Provider credential", credential(name, key).map(|_| ()));
        }
        if let Some(hook) = &profile.hooks.system_one
            && hook.enabled
        {
            check(
                "System One credential",
                credential(name, &hook.token_env).map(|_| ()),
            );
        }
        for server in profile.mcp.values() {
            if let Some(token) = &server.token_env {
                check("MCP credential", credential(name, token).map(|_| ()));
            }
        }
        if let Some(slack) = &profile.slack {
            check(
                "Slack credentials",
                (|| {
                    let app = credential(name, &slack.app_token_env)?;
                    let bot = credential(name, &slack.bot_token_env)?;
                    ensure!(app.starts_with("xapp-") && bot.starts_with("xoxb-"));
                    Ok(())
                })(),
            );
            check(
                "Slack receipt state",
                report_receipts::<String>(&directory.join(format!(".lauren-slack-{name}.json"))),
            );
        }
        if let Some(telegram) = &profile.telegram {
            match crate::daemon::telegram_token(name, telegram).and_then(|token| {
                Ok(token
                    .split_once(':')
                    .context("invalid token")?
                    .0
                    .parse::<u64>()?)
            }) {
                Ok(bot) => {
                    check("Telegram credential", Ok(()));
                    check(
                        "Telegram receipt state",
                        report_receipts::<i64>(
                            &directory.join(format!(".lauren-telegram-{bot}.json")),
                        ),
                    );
                }
                Err(error) => check("Telegram credential", Err(error)),
            }
        }
        if let Some(whatsapp) = &profile.whatsapp {
            check(
                "WhatsApp linked device",
                linked_device(directory, name, whatsapp),
            );
        }
    }
    ensure!(healthy, "local diagnostics found issues");
    Ok(())
}

fn report_receipts<K: crate::telegram_receipts::ReceiptKey>(path: &Path) -> Result<()> {
    let (interrupted, unconfirmed) = crate::telegram_receipts::inspect::<K>(path)?;
    if interrupted != 0 || unconfirmed != 0 {
        println!(
            "  Delivery records: {interrupted} open claims, {unconfirmed} unconfirmed outcomes"
        );
    }
    Ok(())
}

fn linked_device(directory: &Path, profile: &str, settings: &WhatsApp) -> Result<()> {
    use rusqlite::{Connection, OpenFlags};
    let account = directory.join(format!(".lauren-whatsapp-{profile}-{}", settings.account));
    let meta = fs::symlink_metadata(&account)?;
    ensure!(meta.is_dir() && meta.permissions().mode() & 0o077 == 0);
    let path = account.join("device.sqlite");
    let meta = fs::symlink_metadata(&path)?;
    ensure!(meta.is_file() && meta.permissions().mode() & 0o077 == 0);
    let mut uri =
        reqwest::Url::from_file_path(path).map_err(|_| anyhow::anyhow!("invalid state path"))?;
    uri.set_query(Some("immutable=1"));
    let connection = Connection::open_with_flags(
        uri.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    let mut statement = connection.prepare("SELECT pn FROM device WHERE pn != '' LIMIT 1")?;
    let phone: String = statement.query_row([], |row| row.get(0))?;
    let jid: whatsapp_rust::prelude::Jid = phone
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid linked device"))?;
    ensure!(jid.is_pn() && jid.user.as_str() == settings.account);
    Ok(())
}
