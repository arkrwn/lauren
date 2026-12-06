//! A deliberately text-only route shared by machine integrations.
use anyhow::{Context, Result, ensure};
use lauren::{
    config::Config,
    provider::{History, ModelTurn, decision},
};
use std::{path::Path, time::Duration};

#[derive(Clone)]
pub(crate) struct AgentChat {
    config: Config,
    name: String,
    client: reqwest::Client,
}
impl AgentChat {
    pub(crate) fn open(path: &Path, name: String) -> Result<Self> {
        let config = Config::load(path).context("Cannot load the agent profile settings.")?;
        ensure!(
            config.profiles.contains_key(&name),
            "Unknown agent profile."
        );
        config.unlock(path, false).context(
            "Configure the private vault unlock file before launching the agent connection.",
        )?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(45))
            .build()?;
        Ok(Self {
            config,
            name,
            client,
        })
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub(crate) async fn answer(&self, prompt: &str, history: &History) -> Result<String> {
        let profile = &self.config.profiles[&self.name];
        ensure!(
            !profile
                .hooks
                .ignore_prefixes
                .iter()
                .any(|prefix| prompt.starts_with(prefix)),
            "Turn denied by profile."
        );
        if let Some(hook) = &profile.hooks.system_one {
            let verdict = decision(&self.client, &self.name, hook, prompt).await?;
            ensure!(verdict.rejection().is_none(), "Turn denied by profile.");
        }
        let mut reply = ModelTurn {
            interactive_portal: false,
            conversation_session: None,
            client: &self.client,
            profile_name: &self.name,
            providers: &self.config.providers,
            profile,
            history,
            prompt,
        }
        .answer(|| Ok(true))
        .await?;
        reply.truncate(reply.floor_char_boundary(65_536));
        Ok(reply)
    }
}
