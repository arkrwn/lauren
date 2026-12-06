//! Reviewed official endpoints. Never import executable routes from a public model index.
use crate::config::{Protocol, Provider};
use serde::Serialize;

#[derive(Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub protocol: Protocol,
    pub base_url: &'static str,
    pub billing: &'static str,
    pub model: &'static str,
    pub docs: &'static str,
}

macro_rules! preset {
    ($id:literal, $label:literal, $url:literal, $docs:literal) => {
        preset!(
            $id,
            $label,
            OpenaiCompatible,
            $url,
            "API key / token",
            "",
            $docs
        )
    };
    ($id:literal, $label:literal, $proto:ident, $url:literal, $billing:literal, $model:literal, $docs:literal) => {
        Preset {
            id: $id,
            label: $label,
            protocol: Protocol::$proto,
            base_url: $url,
            billing: $billing,
            model: $model,
            docs: $docs,
        }
    };
}

pub const GO_BASE: &str = "https://opencode.ai/inference/go/openai/v1";
pub const CONSOLE_BASE: &str = "https://opencode.ai/inference/openai/v1";
pub const KIMI_CODE_BASE: &str = "https://api.kimi.ai/coding/v1";

pub static PRESETS: &[Preset] = &[
    preset!(
        "opencode-go",
        "OpenCode Go",
        OpenaiCompatible,
        "https://opencode.ai/inference/go/openai/v1",
        "Subscription",
        "glm-5.3-flash",
        "https://opencode.ai/docs/console/go/"
    ),
    preset!(
        "minimax-plan",
        "MiniMax (subscription)",
        OpenaiCompatible,
        "https://api.minimax.io/v1",
        "Subscription",
        "MiniMax-M3.1-Flash",
        "https://platform.minimax.io/docs/m-plan/faq"
    ),
    preset!(
        "kimi-code",
        "Kimi Code",
        OpenaiCompatible,
        "https://api.kimi.ai/coding/v1",
        "Subscription",
        "k3-256k",
        "https://www.kimi.com/code/docs/en/"
    ),
    preset!(
        "synthetic",
        "Synthetic",
        OpenaiCompatible,
        "https://api.synthetic.new/v1",
        "Plan or metered",
        "",
        "https://synthetic.new/"
    ),
    preset!(
        "opencode",
        "OpenCode Console",
        "https://opencode.ai/inference/openai/v1",
        "https://opencode.ai/docs/console/models"
    ),
    preset!(
        "openrouter",
        "OpenRouter",
        OpenaiCompatible,
        "https://openrouter.ai/api/v1",
        "API key / token",
        "openrouter/free",
        "https://openrouter.ai/docs/quickstart"
    ),
    preset!(
        "openai",
        "OpenAI Platform",
        OpenaiCompatible,
        "https://api.openai.com/v1",
        "API key / token",
        "gpt-4.1-mini",
        "https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create"
    ),
    preset!(
        "anthropic",
        "Anthropic Console",
        AnthropicCompatible,
        "https://api.anthropic.com/v1",
        "API key / token",
        "",
        "https://platform.claude.com/docs/en/api/messages"
    ),
    preset!(
        "deepseek",
        "DeepSeek",
        OpenaiCompatible,
        "https://api.deepseek.com/v1",
        "API key / token",
        "deepseek-chat",
        "https://api-docs.deepseek.com/"
    ),
    preset!(
        "groq",
        "Groq",
        "https://api.groq.com/openai/v1",
        "https://console.groq.com/docs/openai"
    ),
    preset!(
        "gemini",
        "Google Gemini API",
        "https://generativelanguage.googleapis.com/v1beta/openai",
        "https://aistudio.google.com/docs/openai"
    ),
    preset!(
        "xai",
        "xAI",
        "https://api.x.ai/v1",
        "https://docs.x.ai/developers/quickstart"
    ),
    preset!(
        "mistral",
        "Mistral",
        "https://api.mistral.ai/v1",
        "https://docs.mistral.ai/getting-started/quickstart/"
    ),
    preset!(
        "together",
        "Together AI",
        "https://api.together.ai/v1",
        "https://docs.together.ai/docs/inference/openai-compatibility"
    ),
    preset!(
        "fireworks",
        "Fireworks AI",
        "https://api.fireworks.ai/inference/v1",
        "https://docs.fireworks.ai/"
    ),
    preset!(
        "cerebras",
        "Cerebras",
        "https://api.cerebras.ai/v1",
        "https://inference-docs.cerebras.ai/"
    ),
    preset!(
        "sambanova",
        "SambaNova",
        "https://api.sambanova.ai/v1",
        "https://docs.sambanova.ai/"
    ),
    preset!(
        "kimi-platform",
        "Kimi Platform",
        "https://api.moonshot.ai/v1",
        "https://platform.kimi.ai/docs"
    ),
    preset!(
        "zai",
        "Z.ai API",
        "https://api.z.ai/api/paas/v4",
        "https://docs.z.ai/"
    ),
    preset!(
        "qwen-sg",
        "Alibaba Model Studio (Singapore)",
        "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        "https://www.alibabacloud.com/help/en/model-studio/compatibility-of-openai-with-dashscope"
    ),
    preset!(
        "nvidia",
        "NVIDIA NIM",
        "https://integrate.api.nvidia.com/v1",
        "https://build.nvidia.com/"
    ),
    preset!(
        "huggingface",
        "Hugging Face Inference",
        "https://router.huggingface.co/v1",
        "https://huggingface.co/docs/inference-providers/"
    ),
    preset!(
        "cohere",
        "Cohere",
        "https://api.cohere.ai/compatibility/v1",
        "https://docs.cohere.com/docs/compatibility-api"
    ),
    preset!(
        "deepinfra",
        "DeepInfra",
        "https://api.deepinfra.com/v1/openai",
        "https://deepinfra.com/docs/openai_api"
    ),
    preset!(
        "venice",
        "Venice AI",
        "https://api.venice.ai/api/v1",
        "https://docs.venice.ai/"
    ),
    preset!(
        "nebius",
        "Nebius Token Factory",
        "https://api.tokenfactory.nebius.com/v1",
        "https://docs.tokenfactory.nebius.com/"
    ),
    preset!(
        "reka",
        "Reka",
        "https://api.reka.ai/v1",
        "https://docs.reka.ai/overview"
    ),
    preset!(
        "aimlapi",
        "AI/ML API",
        "https://api.aimlapi.com/v1",
        "https://docs.aimlapi.com/api-references/text-models-llm"
    ),
    preset!(
        "ollama",
        "Ollama (local)",
        OpenaiCompatible,
        "http://127.0.0.1:11434/v1",
        "Local",
        "",
        "https://docs.ollama.com/openai"
    ),
];

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

pub fn endpoint_is(provider: &Provider, base: &str) -> bool {
    provider.protocol == Protocol::OpenaiCompatible
        && provider.base_url.trim_end_matches('/') == base
}

pub fn opencode_catalog(provider: &Provider) -> Option<&'static str> {
    if endpoint_is(provider, GO_BASE) {
        Some("https://opencode.ai/inference/go/v1/models")
    } else if endpoint_is(provider, CONSOLE_BASE) {
        Some("https://opencode.ai/inference/v1/models")
    } else {
        None
    }
}

pub fn interactive_only(provider: &Provider) -> bool {
    reqwest::Url::parse(&provider.base_url).is_ok_and(|u| {
        matches!(u.host_str(), Some("api.kimi.ai" | "api.kimi.com"))
            && (u.path() == "/coding" || u.path().starts_with("/coding/"))
    })
}

pub fn known_kimi_models(provider: &Provider) -> Option<Vec<String>> {
    interactive_only(provider).then(|| {
        [
            "k3.1-pro",
            "k3.1-pro-highspeed",
            "k3",
            "k3-256k",
            "kimi-for-coding",
            "kimi-for-coding-highspeed",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    })
}

pub fn block_fallback(provider: &Provider) -> bool {
    endpoint_is(provider, GO_BASE) || interactive_only(provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn official_catalog_is_unique_and_https_except_local() {
        let mut ids = std::collections::BTreeSet::new();
        for p in PRESETS {
            assert!(ids.insert(p.id));
            let url = crate::config::endpoint(p.base_url).unwrap();
            assert!(url.scheme() == "https" || p.id == "ollama");
            assert!(!p.docs.is_empty());
        }
        assert!(ids.len() >= 25);
        assert_eq!(preset("opencode-go").unwrap().base_url, GO_BASE);
        assert_eq!(preset("opencode").unwrap().base_url, CONSOLE_BASE);
        assert_eq!(preset("kimi-code").unwrap().base_url, KIMI_CODE_BASE);
    }
}
