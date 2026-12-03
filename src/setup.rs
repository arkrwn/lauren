use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
};
use lauren::{
    config::{
        Config, Profile, Protocol, Provider, Slack, Telegram, VaultSettings, WhatsApp, endpoint,
    },
    provider,
    vault::Vault,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::Line,
    widgets::{Block, List, ListItem, Paragraph, Wrap},
};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::Path,
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

const LABELS: [&str; 22] = [
    "Profile",
    "Provider",
    "Protocol",
    "Base URL",
    "Model ID",
    "API key",
    "Soul",
    "Stream chat replies",
    "Enable Telegram",
    "Telegram bot token",
    "Telegram allowed user IDs",
    "Enable Slack",
    "Slack app token",
    "Slack bot token",
    "Slack allowed user IDs",
    "Slack allowed channel IDs",
    "Vault passphrase",
    "Confirm new vault passphrase",
    "Enable WhatsApp",
    "WhatsApp handset (international digits)",
    "WhatsApp allowed numbers",
    "Profile rules",
];
const PRESETS: [(&str, &str, &str); 6] = [
    (
        "openrouter",
        "openai_compatible",
        "https://openrouter.ai/api/v1",
    ),
    ("deepseek", "openai_compatible", "https://api.deepseek.com"),
    ("openai", "openai_compatible", "https://api.openai.com/v1"),
    (
        "anthropic",
        "anthropic_compatible",
        "https://api.anthropic.com/v1",
    ),
    (
        "custom-openai",
        "openai_compatible",
        "http://127.0.0.1:11434/v1",
    ),
    (
        "custom-anthropic",
        "anthropic_compatible",
        "http://127.0.0.1:11434/v1",
    ),
];
const SECRET: [usize; 6] = [5, 9, 12, 13, 16, 17];

fn read_config(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(
                m.is_file() && m.len() <= 1024 * 1024,
                "settings must be a regular file of at most 1 MiB"
            );
            Ok(Some(fs::read_to_string(path)?))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
struct Models {
    ids: Vec<String>,
    query: String,
    row: usize,
}
impl Models {
    fn matches(&self) -> impl Iterator<Item = &String> {
        let query = self.query.to_ascii_lowercase();
        self.ids
            .iter()
            .filter(move |id| id.to_ascii_lowercase().contains(&query))
    }
}
type PendingSecrets = Vec<(String, usize)>;
struct Form {
    original: Option<String>,
    config: Config,
    selected: Option<String>,
    values: [Zeroizing<String>; LABELS.len()],
    focus: usize,
    models: Option<Models>,
    status: String,
    replace: bool,
    dirty: bool,
}
impl Form {
    fn open(path: &Path) -> Result<Self> {
        let original = read_config(path)?;
        let config: Config = toml::from_str(original.as_deref().unwrap_or(crate::EXAMPLE))
            .map_err(|e| anyhow::anyhow!("invalid settings TOML at {:?}", e.span()))?;
        config.validate()?;
        let name = config.profiles.keys().next().context("no profile")?.clone();
        let mut form = Self {
            original,
            config,
            selected: None,
            values: std::array::from_fn(|_| Zeroizing::new(String::new())),
            focus: 0,
            models: None,
            status:
                "F7 chooses a provider preset; blank credential fields keep configured secrets."
                    .into(),
            replace: false,
            dirty: false,
        };
        form.select(&name);
        Ok(form)
    }
    fn set(&mut self, i: usize, s: impl Into<String>) {
        self.values[i] = Zeroizing::new(s.into());
    }
    fn get(&self, i: usize) -> &str {
        self.values[i].as_str()
    }
    fn on(&self, i: usize) -> bool {
        self.get(i) == "on"
    }
    fn select(&mut self, name: &str) {
        let profile = self.config.profiles[name].clone();
        let provider = self.config.providers[&profile.provider].clone();
        self.selected = Some(name.into());
        self.values = std::array::from_fn(|_| Zeroizing::new(String::new()));
        self.set(0, name);
        self.set(1, profile.provider);
        self.set(
            2,
            match provider.protocol {
                Protocol::OpenaiCompatible => "openai_compatible",
                Protocol::AnthropicCompatible => "anthropic_compatible",
            },
        );
        self.set(3, provider.base_url);
        self.set(4, profile.model);
        self.set(6, profile.soul);
        self.set(21, profile.rules);
        self.set(7, if profile.stream_replies { "on" } else { "off" });
        self.set(
            8,
            if profile.telegram.is_some() {
                "on"
            } else {
                "off"
            },
        );
        if let Some(t) = profile.telegram {
            self.set(
                10,
                t.allowed_users
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        self.set(11, if profile.slack.is_some() { "on" } else { "off" });
        if let Some(s) = profile.slack {
            self.set(14, s.allowed_users.join(", "));
            self.set(15, s.allowed_channels.join(", "));
        }
        self.set(
            18,
            if profile.whatsapp.is_some() {
                "on"
            } else {
                "off"
            },
        );
        if let Some(w) = profile.whatsapp {
            self.set(19, w.account);
            self.set(20, w.allowed_users.join(", "));
        }
        self.dirty = false;
    }
    fn draft(&self) -> Result<(Config, PendingSecrets)> {
        let mut cfg = self.config.clone();
        let name = self.get(0);
        ensure!(
            !name.is_empty()
                && name.len() <= 48
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "enter a profile name (letters, numbers, hyphen or underscore)"
        );
        let old = self.selected.as_ref().and_then(|n| cfg.profiles.get(n));
        ensure!(
            self.original.is_none() || old.is_some() || !cfg.profiles.contains_key(name),
            "profile already exists"
        );
        let provider = self.provider()?;
        let same_provider =
            old.is_some_and(|p| self.get(1) == p.provider && self.same_provider(&provider));
        let provider_name = if same_provider {
            self.get(1).to_owned()
        } else {
            ensure!(
                !self.get(1).is_empty()
                    && self.get(1).len() <= 96
                    && self
                        .get(1)
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                "enter a provider name"
            );
            // Profile-owned provider IDs prevent changing endpoints in other profiles.
            let id = format!(
                "setup-{name}-{}",
                self.get(1).trim_start_matches(&format!("setup-{name}-"))
            );
            ensure!(
                !cfg.profiles
                    .iter()
                    .any(|(n, p)| n != name && p.provider == id),
                "provider is shared; choose a different provider name"
            );
            id
        };
        let mut profile = old.cloned().unwrap_or(Profile {
            provider: String::new(),
            model: String::new(),
            api_key_env: None,
            soul: String::new(),
            rules: String::new(),
            stream_replies: false,
            slack: None,
            telegram: None,
            whatsapp: None,
            history: None,
            speech: None,
            mcp: Default::default(),
            skills: Default::default(),
            skill_files: Default::default(),
            loaded_skills: Default::default(),
            hooks: Default::default(),
            permissions: Default::default(),
        });
        profile.provider = provider_name.clone();
        profile.model = self.get(4).trim().into();
        profile.soul = self.get(6).trim().into();
        profile.rules = self.get(21).trim().into();
        profile.stream_replies = self.on(7);
        let mut pending = Vec::new();
        let mut reference = |old: Option<&str>, i: usize, label: &str| {
            if self.get(i).is_empty() {
                old.map(str::to_owned)
                    .with_context(|| format!("enter {label}"))
            } else {
                let r = format!("LAUREN_{}", rand_ref()?);
                pending.push((r.clone(), i));
                Ok(r)
            }
        };
        profile.api_key_env =
            if !self.get(5).is_empty() || same_provider && profile.api_key_env.is_some() {
                Some(reference(
                    profile.api_key_env.as_deref().filter(|_| same_provider),
                    5,
                    "the provider API key",
                )?)
            } else {
                None
            };
        profile.telegram = if self.on(8) {
            if !self.get(9).is_empty() {
                telegram_token(self.get(9))?;
            }
            Some(Telegram {
                token_env: reference(
                    profile.telegram.as_ref().map(|t| t.token_env.as_str()),
                    9,
                    "the Telegram bot token",
                )?,
                allowed_users: split(self.get(10))
                    .map(str::parse)
                    .collect::<std::result::Result<Vec<i64>, _>>()
                    .context("Telegram user IDs must be positive numbers")?,
            })
        } else {
            None
        };
        profile.slack = if self.on(11) {
            for (i, prefix) in [(12, "xapp-"), (13, "xoxb-")] {
                ensure!(
                    self.get(i).is_empty() || self.get(i).starts_with(prefix),
                    "wrong Slack token type"
                );
            }
            Some(Slack {
                app_token_env: reference(
                    profile.slack.as_ref().map(|s| s.app_token_env.as_str()),
                    12,
                    "the Slack app token",
                )?,
                bot_token_env: reference(
                    profile.slack.as_ref().map(|s| s.bot_token_env.as_str()),
                    13,
                    "the Slack bot token",
                )?,
                allowed_users: split(self.get(14)).map(str::to_owned).collect(),
                allowed_channels: split(self.get(15)).map(str::to_owned).collect(),
            })
        } else {
            None
        };
        profile.whatsapp = self.on(18).then(|| WhatsApp {
            account: self.get(19).trim().into(),
            allowed_users: split(self.get(20)).map(str::to_owned).collect(),
        });
        cfg.providers.insert(provider_name, provider);
        if self.original.is_none() {
            // The example profile is only a template until the first save.
            cfg.profiles.clear();
            if let Some(key) = &profile.api_key_env
                && !pending.iter().any(|(reference, _)| reference == key)
            {
                lauren::config::secret(key).context("enter the provider API key")?;
            }
        }
        cfg.profiles.insert(name.into(), profile);
        cfg.validate()?;
        Ok((cfg, pending))
    }
    fn provider(&self) -> Result<Provider> {
        let protocol = match self.get(2) {
            "openai_compatible" => Protocol::OpenaiCompatible,
            "anthropic_compatible" => Protocol::AnthropicCompatible,
            _ => bail!("choose a provider protocol: press Space on Protocol"),
        };
        let url = endpoint(self.get(3).trim())?;
        Ok(Provider {
            protocol,
            base_url: url.as_str().trim_end_matches('/').into(),
        })
    }
    fn same_provider(&self, new: &Provider) -> bool {
        self.selected
            .as_ref()
            .and_then(|n| self.config.profiles.get(n))
            .and_then(|p| self.config.providers.get(&p.provider))
            .is_some_and(|old| {
                old.protocol == new.protocol
                    && endpoint(&old.base_url)
                        .ok()
                        .map(|u| u.as_str().trim_end_matches('/').to_owned())
                        .as_deref()
                        == Some(new.base_url.as_str())
            })
    }
    fn secret(&self, path: &Path, i: usize) -> Result<Option<Zeroizing<String>>> {
        if !self.get(i).is_empty() {
            return Ok(Some(Zeroizing::new(self.get(i).to_owned())));
        }
        let Some(profile) = self
            .selected
            .as_ref()
            .and_then(|n| self.config.profiles.get(n))
        else {
            return Ok(None);
        };
        let reference = match i {
            5 if self.get(1) == profile.provider && self.same_provider(&self.provider()?) => {
                profile.api_key_env.as_deref()
            }
            9 => profile.telegram.as_ref().map(|t| t.token_env.as_str()),
            12 => profile.slack.as_ref().map(|t| t.app_token_env.as_str()),
            13 => profile.slack.as_ref().map(|t| t.bot_token_env.as_str()),
            _ => None,
        };
        let Some(reference) = reference else {
            return Ok(None);
        };
        if let Some(storage) = self.config.vault_path(path) {
            let pass = self.pass(false)?;
            let vault = Vault::read(&storage, pass.as_bytes())?;
            Ok(vault
                .get(self.get(0), reference)
                .map(|s| Zeroizing::new(s.into())))
        } else {
            Ok(lauren::config::secret(reference).ok().map(Zeroizing::new))
        }
    }
    fn pass(&self, creating: bool) -> Result<Zeroizing<String>> {
        if self.get(16).is_empty() {
            ensure!(
                !creating,
                "enter and confirm a new vault passphrase (at least 12 bytes)"
            );
            return lauren::vault::passphrase(false);
        }
        ensure!(
            !creating || self.get(16) == self.get(17),
            "vault passphrases do not match"
        );
        ensure!(
            self.get(16).len() >= 12 && self.get(16).len() <= 4096,
            "vault passphrase must be 12 to 4096 bytes"
        );
        Ok(Zeroizing::new(self.get(16).to_owned()))
    }
    fn save(&mut self, path: &Path) -> Result<()> {
        let (mut cfg, pending) = self.draft()?;
        cfg.load_skill_files(path)?;
        let parent = directory(path);
        let mut lock_opts = fs::OpenOptions::new();
        lock_opts
            .create(true)
            .read(true)
            .write(true)
            .truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            lock_opts.mode(0o600);
        }
        let lock = lock_opts.open(parent.join(".lauren-setup.lock"))?;
        lock.lock()?;
        ensure!(
            read_config(path)? == self.original,
            "settings changed on disk; restart setup without overwriting"
        );
        let migrating = cfg.vault.is_none() && !pending.is_empty();
        if migrating {
            cfg.vault = Some(VaultSettings {
                path: "secrets.vault".into(),
            });
        }
        let clean = toml::to_string_pretty(&cfg)?;
        ensure!(clean.len() <= 1024 * 1024, "settings exceed 1 MiB");
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(clean.as_bytes())?;
        tmp.as_file().sync_all()?;
        if let Some(storage) = cfg.vault_path(path) {
            ensure!(
                !migrating || !storage.exists(),
                "secrets.vault already exists; refusing to replace an unreferenced vault"
            );
            let pass = self.pass(!storage.exists())?;
            Vault::update(&storage, pass.as_bytes(), |vault| {
                for (key, i) in &pending {
                    vault.set(self.get(0), key, self.get(*i))?;
                }
                for (name, profile) in &cfg.profiles {
                    for key in refs(profile) {
                        if vault.get(name, key).is_none() {
                            ensure!(
                                migrating,
                                "vault missing credential reference {name}/{key}; refusing to save an unusable configuration"
                            );
                            let s =
                                Zeroizing::new(lauren::config::secret(key).with_context(|| {
                                    format!("load existing {name}/{key} before encrypting settings")
                                })?);
                            vault.set(name, key, &s)?;
                        }
                    }
                }
                Ok(())
            })?;
        }
        tmp.persist(path).map_err(|e| e.error)?;
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        self.original = Some(clean);
        self.config = cfg;
        let name = self.get(0).to_owned();
        self.select(&name);
        Ok(())
    }
    fn recover_unlock_file(&mut self, path: &Path) -> Result<()> {
        let destination = std::env::var_os("LAUREN_VAULT_PASSWORD_FILE")
            .context("set LAUREN_VAULT_PASSWORD_FILE to the service's missing unlock file")?;
        let destination = Path::new(&destination);
        let storage = self.config.vault_path(path).context("save a vault first")?;
        ensure!(
            !self.get(16).is_empty(),
            "enter the existing vault passphrase"
        );
        let pass = self.pass(false)?;
        Vault::read(&storage, pass.as_bytes())?;
        let parent = directory(destination);
        let mut file = tempfile::NamedTempFile::new_in(parent)
            .context("cannot create a private file in the service unlock directory")?;
        file.write_all(pass.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(destination).map_err(|e| {
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                anyhow::anyhow!("service unlock file already exists; choose an unused path")
            } else {
                anyhow::anyhow!("cannot install service unlock file: {}", e.error.kind())
            }
        })?;
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        self.set(16, "");
        self.set(17, "");
        Ok(())
    }
    fn preset(&mut self) {
        let name = self.get(1);
        let i = PRESETS
            .iter()
            .position(|p| {
                name == p.0
                    || self
                        .selected
                        .as_ref()
                        .is_some_and(|n| name == format!("setup-{n}-{}", p.0))
            })
            .map_or(0, |i| (i + 1) % PRESETS.len());
        for (field, value) in [
            (1, PRESETS[i].0),
            (2, PRESETS[i].1),
            (3, PRESETS[i].2),
            (4, ""),
            (5, ""),
        ] {
            self.set(field, value);
        }
        self.dirty = true;
    }
    fn editable(&self) -> bool {
        !matches!(self.focus, 2 | 7 | 8 | 11 | 18)
            && (self.focus != 0 || self.original.is_none() || self.selected.is_none())
    }
    fn append(&mut self, text: &str) {
        if !self.editable() {
            return;
        }
        if SECRET.contains(&self.focus) && text.chars().any(char::is_control) {
            self.status = "Secret input rejected: paste only one line.".into();
            return;
        }
        let i = self.focus;
        for c in text
            .chars()
            .filter(|c| !c.is_control() || (matches!(i, 6 | 21) && *c == '\n'))
        {
            if self.values[i].len() + c.len_utf8() > 8192 {
                break;
            }
            self.values[i].push(c);
            self.dirty = true;
        }
    }
}
fn rand_ref() -> Result<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0_u8; 12];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("entropy unavailable"))?;
    Ok(bytes.iter().map(|x| format!("{x:02X}")).collect())
}
fn refs(p: &Profile) -> impl Iterator<Item = &str> {
    p.api_key_env
        .iter()
        .map(String::as_str)
        .chain(p.history.iter().map(|history| history.key_env.as_str()))
        .chain(
            p.mcp
                .values()
                .filter_map(|server| server.token_env.as_deref()),
        )
        .chain(
            p.speech
                .iter()
                .filter_map(|speech| speech.api_key_env.as_deref()),
        )
        .chain(p.telegram.iter().map(|t| t.token_env.as_str()))
        .chain(
            p.slack
                .iter()
                .flat_map(|s| [s.app_token_env.as_str(), s.bot_token_env.as_str()]),
        )
        .chain(
            p.hooks
                .system_one
                .iter()
                .filter(|hook| hook.enabled)
                .map(|hook| hook.token_env.as_str()),
        )
}
fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|x| !x.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
fn split(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
}
fn telegram_token(s: &str) -> Result<()> {
    let (id, suffix) = s.split_once(':').context("expected a BotFather token")?;
    ensure!(
        !id.is_empty()
            && id.bytes().all(|c| c.is_ascii_digit())
            && suffix.len() >= 16
            && suffix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
        "invalid Telegram bot token format"
    );
    Ok(())
}

#[derive(Default)]
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), event::DisableBracketedPaste);
        let _ = ratatui::try_restore();
    }
}
fn draw(f: &mut Frame, app: &Form) {
    let area = f.area();
    let [head, body, status, help] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(2),
        Constraint::Length(2),
        Constraint::Length(3),
    ])
    .areas(area);
    f.render_widget(
        Paragraph::new(" Lauren Setup | Profiles / Models / Chat / Vault")
            .style(Style::new().fg(Color::Cyan)),
        head,
    );
    if let Some(models) = &app.models {
        let capacity = usize::from(body.height.saturating_sub(3)).max(1);
        let start = models.row.saturating_sub(capacity - 1);
        let items: Vec<_> = std::iter::once(ListItem::new(format!("Search: {}", models.query)))
            .chain(
                models
                    .matches()
                    .enumerate()
                    .skip(start)
                    .take(capacity)
                    .map(|(i, id)| {
                        ListItem::new(id.as_str()).style(if i == models.row {
                            Style::new().fg(Color::Black).bg(Color::Cyan)
                        } else {
                            Style::new()
                        })
                    }),
            )
            .collect();
        f.render_widget(
            List::new(items).block(Block::bordered().title("Provider model catalog")),
            body,
        );
    } else {
        let capacity = usize::from(body.height.saturating_sub(2)).max(1);
        let start = app.focus.saturating_sub(capacity - 1);
        let rows: Vec<_> = LABELS
            .iter()
            .enumerate()
            .skip(start)
            .take(capacity)
            .map(|(i, label)| {
                let value = if SECRET.contains(&i) {
                    if app.get(i).is_empty() {
                        "(not entered)".into()
                    } else {
                        "********".into()
                    }
                } else {
                    app.get(i)
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .collect::<String>()
                };
                let caret = if i == app.focus && app.replace {
                    " [replace on type]"
                } else {
                    ""
                };
                ListItem::new(Line::raw(format!(" {label:<30} {value}{caret}"))).style(
                    if i == app.focus {
                        Style::new().fg(Color::Black).bg(Color::Cyan)
                    } else {
                        Style::new()
                    },
                )
            })
            .collect();
        f.render_widget(
            List::new(rows).block(Block::bordered().title("Profile settings")),
            body,
        );
    }
    f.render_widget(
        Paragraph::new(app.status.as_str()).wrap(Wrap { trim: true }),
        status,
    );
    let hint = if app.models.is_some() {
        "Type to filter | Up/Down select | Enter apply | Esc cancel"
    } else {
        "Tab/Up/Down move | Enter edit/replace | Space toggle | F2 next profile | F3 new profile\nF4 fetch models | F5 check chat tokens | F6 save | F7 provider | F8 create service unlock file | Esc exit"
    };
    f.render_widget(Paragraph::new(hint).wrap(Wrap { trim: true }), help);
}
async fn chat_check(app: &Form, path: &Path, client: &reqwest::Client) -> Result<String> {
    let mut notes = vec![];
    if app.on(8) {
        let token = app
            .secret(path, 9)?
            .context("enter the Telegram bot token")?;
        telegram_token(&token)?;
        let response = client
            .get(format!(
                "https://api.telegram.org/bot{}/getMe",
                token.as_str()
            ))
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Telegram connection failed"))?;
        let body = provider::setup_json(response).await?;
        ensure!(
            body["ok"] == true && body["result"]["is_bot"] == true,
            "Telegram did not verify a bot token"
        );
        notes.push("Telegram bot token OK");
    }
    if app.on(11) {
        for (field, prefix, method) in [
            (12, "xapp-", "apps.connections.open"),
            (13, "xoxb-", "auth.test"),
        ] {
            let token = app
                .secret(path, field)?
                .context("enter both Slack tokens")?;
            ensure!(token.starts_with(prefix), "wrong Slack token type");
            let response = client
                .post(format!("https://slack.com/api/{method}"))
                .bearer_auth(token.as_str())
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("Slack connection failed"))?;
            ensure!(
                provider::setup_json(response).await?["ok"] == true,
                "Slack rejected {method}; check token and scopes"
            );
        }
        notes.push("Slack app and bot tokens OK");
    }
    ensure!(
        !notes.is_empty(),
        "enable Telegram or Slack before checking"
    );
    Ok(format!("{}. No message was sent.", notes.join("; ")))
}
async fn fetch_models(app: &Form, path: &Path, client: &reqwest::Client) -> Result<Vec<String>> {
    let provider = app.provider()?;
    let key = app.secret(path, 5)?;
    let host = endpoint(&provider.base_url)?;
    ensure!(
        key.is_some() || matches!(host.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        "enter the provider key before fetching models"
    );
    let fetch = tokio::time::timeout(
        Duration::from_secs(12),
        provider::list_models(client, &provider, key.as_ref().map(|k| k.as_str())),
    );
    tokio::pin!(fetch);
    loop {
        tokio::select! {
            result = &mut fetch => return result.context("catalog timed out")?,
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                if event::poll(Duration::ZERO)?
                    && let Event::Key(key) = event::read()?
                    && key.kind != KeyEventKind::Release
                    && (key.code == KeyCode::Esc
                        || key.code == KeyCode::Char('c')
                            && key.modifiers.contains(KeyModifiers::CONTROL))
                {
                    bail!("catalog lookup cancelled");
                }
            }
        }
    }
}

pub async fn run(path: &Path) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Lauren Setup requires an interactive terminal"
    );
    let mut app = Form::open(path)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8))
        .build()?;
    let mut term = ratatui::try_init()?;
    let _restore = Restore;
    execute!(io::stdout(), event::EnableBracketedPaste)?;
    loop {
        term.draw(|f| draw(f, &app))?;
        let evt = event::read()?;
        if let Event::Paste(mut s) = evt {
            if let Some(models) = &mut app.models {
                let left = 512_usize.saturating_sub(models.query.chars().count());
                models
                    .query
                    .extend(s.chars().filter(|c| !c.is_control()).take(left));
                models.row = 0;
            } else if !SECRET.contains(&app.focus) || !s.chars().any(char::is_control) {
                if app.replace && app.editable() {
                    app.set(app.focus, "");
                    app.replace = false;
                }
                if matches!(app.focus, 1 | 3) {
                    app.set(5, "");
                }
                app.append(&s);
            } else {
                app.status = "Secret input rejected: paste only one line.".into();
            }
            s.zeroize();
            continue;
        }
        let Event::Key(key) = evt else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            if !app.dirty {
                return Ok(());
            }
            app.status = "Unsaved changes. F6 saves; press Esc twice to discard and exit.".into();
            continue;
        }
        if let Some(models) = &mut app.models {
            match key.code {
                KeyCode::Esc => app.models = None,
                KeyCode::Down => {
                    models.row = (models.row + 1).min(models.matches().count().saturating_sub(1))
                }
                KeyCode::Up => models.row = models.row.saturating_sub(1),
                KeyCode::Backspace => {
                    models.query.pop();
                    models.row = 0;
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && !c.is_control()
                        && models.query.len() < 512 =>
                {
                    models.query.push(c);
                    models.row = 0;
                }
                KeyCode::Enter => {
                    let id = models.matches().nth(models.row).cloned();
                    if let Some(id) = id {
                        app.set(4, id);
                        app.models = None;
                        app.focus = 4;
                        app.dirty = true;
                        app.status = "Model selected. F6 saves settings.".into();
                    }
                }
                _ => {}
            }
            continue;
        }
        match key.code {
            KeyCode::Esc if app.dirty && !app.status.starts_with("Discard changes?") => {
                app.status = "Discard changes? Esc again exits; F6 saves.".into()
            }
            KeyCode::Esc => return Ok(()),
            KeyCode::Down | KeyCode::Tab => {
                app.focus = (app.focus + 1) % LABELS.len();
                app.replace = false;
            }
            KeyCode::Up | KeyCode::BackTab => {
                app.focus = (app.focus + LABELS.len() - 1) % LABELS.len();
                app.replace = false;
            }
            KeyCode::Enter => {
                app.replace = app.editable();
            }
            KeyCode::Char(' ') if matches!(app.focus, 2 | 7 | 8 | 11 | 18) => {
                let i = app.focus;
                let value = if i == 2 {
                    if app.get(i) == "openai_compatible" {
                        "anthropic_compatible"
                    } else {
                        "openai_compatible"
                    }
                } else if app.on(i) {
                    "off"
                } else {
                    "on"
                };
                app.set(i, value);
                if i == 2 {
                    app.set(5, "");
                }
                app.dirty = true;
            }
            KeyCode::Backspace if app.editable() => {
                let i = app.focus;
                if app.replace || SECRET.contains(&i) {
                    app.set(i, "");
                } else {
                    app.values[i].pop();
                }
                if matches!(i, 1 | 3) {
                    app.set(5, "");
                }
                app.replace = false;
                app.dirty = true;
            }
            KeyCode::Char(c)
                if app.editable()
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && !c.is_control() =>
            {
                if app.replace {
                    app.set(app.focus, "");
                    app.replace = false;
                }
                if matches!(app.focus, 1 | 3) {
                    app.set(5, "");
                }
                app.append(c.encode_utf8(&mut [0; 4]));
            }
            KeyCode::F(2) | KeyCode::F(3) if app.dirty => {
                app.status = "Save or exit before changing profiles.".into()
            }
            KeyCode::F(2) => {
                let next = app
                    .config
                    .profiles
                    .keys()
                    .find(|n| app.selected.as_ref().is_some_and(|s| *n > s))
                    .or(app.config.profiles.keys().next())
                    .unwrap()
                    .clone();
                app.select(&next);
                app.focus = 0;
                app.status = "Loaded profile.".into();
            }
            KeyCode::F(3) => {
                let first = app.config.profiles.keys().next().unwrap().clone();
                app.select(&first);
                let defaults: Config = toml::from_str(crate::EXAMPLE)?;
                app.set(6, defaults.profiles["personal"].soul.clone());
                app.set(21, defaults.profiles["personal"].rules.clone());
                app.selected = None;
                for i in [0, 1, 4, 5, 10, 14, 15, 19, 20] {
                    app.set(i, "");
                }
                app.set(7, "off");
                app.set(8, "off");
                app.set(11, "off");
                app.set(18, "off");
                app.preset();
                app.focus = 0;
                app.status = "New profile: enter its name and choose a provider.".into();
            }
            KeyCode::F(4) => {
                app.status = "Fetching model catalog… Esc cancels.".into();
                term.draw(|f| draw(f, &app))?;
                let result = fetch_models(&app, path, &client).await;
                match result {
                    Ok(ids) => {
                        app.status = format!("{} models from provider.", ids.len());
                        app.models = Some(Models {
                            ids,
                            query: String::new(),
                            row: 0,
                        });
                    }
                    Err(e) => app.status = format!("{e}. Enter a model ID manually if needed."),
                }
            }
            KeyCode::F(5) => {
                app.status = "Checking enabled chat platform credentials…".into();
                term.draw(|f| draw(f, &app))?;
                app.status = match chat_check(&app, path, &client).await {
                    Ok(s) => s,
                    Err(e) => format!("Check failed: {e}"),
                };
            }
            KeyCode::F(6) => {
                app.status = match app.save(path) {
                    Ok(()) => {
                        "Saved. Exit with Esc, then start or restart Lauren with: lauren run".into()
                    }
                    Err(e) => format!("Not saved: {e}"),
                };
                app.replace = false;
            }
            KeyCode::F(7) => {
                app.preset();
                app.focus = 1;
                app.replace = false;
                app.status = "Preset selected. Review Base URL, enter a key, then F4.".into();
            }
            KeyCode::F(8) => {
                app.status = match app.recover_unlock_file(path) {
                    Ok(()) => {
                        "Service unlock file created. You can now restart the service.".into()
                    }
                    Err(e) => format!("Unlock file recovery failed: {e}"),
                };
                app.replace = false;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_provider_url_does_not_reuse_existing_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lauren.toml");
        let mut form = Form::open(&path).unwrap();
        form.set(3, "https://different-provider.example/v1");
        assert!(form.secret(&path, 5).unwrap().is_none());
        assert!(form.draft().is_err());
    }

    #[test]
    fn setup_does_not_overwrite_concurrently_edited_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lauren.toml");
        let mut form = Form::open(&path).unwrap();
        form.set(5, "test-key");
        let other_edit = format!("{}\n# other settings change\n", crate::EXAMPLE);
        fs::write(&path, &other_edit).unwrap();
        assert!(
            form.save(&path)
                .unwrap_err()
                .to_string()
                .contains("changed on disk")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), other_edit);
        assert!(!dir.path().join("secrets.vault").exists());
    }
}
