mod daemon;
mod reconnect;

use anyhow::{Context, Result, bail, ensure};
use lauren::config::Config;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

const EXAMPLE: &str = include_str!("../lauren.example.toml");

fn summary(config: &Config) {
    for (name, p) in &config.profiles {
        println!(
            "{name}: {} / {} (Slack: {}, Telegram: {}, System One: {})",
            p.provider,
            p.model,
            p.slack.is_some(),
            p.telegram.is_some(),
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
fn tui(path: &Path) -> Result<()> {
    loop {
        print!(
            "\nLauren Settings\n  1. List profiles\n  2. Validate TOML\n  3. Edit TOML\n  q. Quit\n> "
        );
        io::stdout().flush()?;
        let mut value = String::new();
        if io::stdin().read_line(&mut value)? == 0 {
            return Ok(());
        }
        let action = match value.trim() {
            "1" => Config::load(path).map(|cfg| summary(&cfg)),
            "2" => Config::load(path).map(|_| println!("Settings valid.")),
            "3" => edit(path),
            "q" => return Ok(()),
            _ => continue,
        };
        if let Err(error) = action {
            eprintln!("{error:#}");
        }
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next().unwrap_or_else(|| OsString::from("help"));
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
        "check" => {
            Config::load(&path)?;
            println!("Settings valid.");
        }
        "profiles" => summary(&Config::load(&path)?),
        "edit" => edit(&path)?,
        "tui" => tui(&path)?,
        "run" => daemon::run(Config::load(&path)?).await?,
        "version" | "--version" => println!("lauren {}", env!("CARGO_PKG_VERSION")),
        "help" | "--help" => {
            println!("lauren <init|check|profiles|edit|tui|run|version> [settings.toml]")
        }
        _ => bail!("unknown command; run lauren help"),
    }
    Ok(())
}
