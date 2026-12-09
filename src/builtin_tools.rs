//! Explicit, manager-reviewed profile tools.
//!
//! Web search is a typed facade over a trusted administrator-configured
//! MCP tool. It does not fetch search result links or run model-generated
//! actions. The action dispatcher owns authorization and approval.

use crate::config::{McpServer, endpoint};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinTools {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<WebSearch>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WebSearch {
    #[serde(default)]
    pub enabled: bool,
    pub endpoint: String,
    pub tool: String,
    pub token_env: Option<String>,
    #[serde(default)]
    pub query_argument: QueryArgument,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryArgument {
    #[default]
    Query,
    Q,
}

pub struct ResolvedSearch {
    pub server: McpServer,
    pub tool: String,
    pub arguments: Value,
    /// Stable commitment to the full approved search and server configuration.
    pub binding: Vec<u8>,
}

impl BuiltinTools {
    pub fn is_empty(&self) -> bool {
        self.web_search.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(search) = &self.web_search {
            endpoint(&search.endpoint)?;
            ensure!(
                (1..=64).contains(&search.tool.len())
                    && search
                        .tool
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
                "invalid web search tool name"
            );
            ensure!(
                search.token_env.as_deref().is_none_or(|name| {
                    let mut bytes = name.bytes();
                    (1..=128).contains(&name.len())
                        && bytes
                            .next()
                            .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
                        && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                }),
                "invalid web search token reference"
            );
        }
        Ok(())
    }

    /// Caller must independently verify actor grants, manager approval and
    /// replay state. Resolve both when creating the request and before dispatch.
    pub fn resolve(&self, query: &str, private: bool) -> Result<ResolvedSearch> {
        ensure!(private, "web search is only available in private chats");
        let search = self
            .web_search
            .as_ref()
            .filter(|search| search.enabled)
            .ok_or_else(|| anyhow::anyhow!("web search is disabled for this profile"))?;
        self.validate()?;
        ensure!(
            !query.trim().is_empty() && query.len() <= 512 && !query.chars().any(char::is_control),
            "invalid web search query"
        );

        let server = McpServer {
            endpoint: search.endpoint.clone(),
            token_env: search.token_env.clone(),
            oauth_expires_unix: None,
            stdio: None,
            legacy_sse: false,
            header_env: Default::default(),
            tools: vec![search.tool.clone()],
        };
        let argument = match search.query_argument {
            QueryArgument::Query => "query",
            QueryArgument::Q => "q",
        };
        let arguments = Value::Object(Map::from_iter([(
            argument.into(),
            Value::String(query.trim().into()),
        )]));
        let data = serde_json::to_vec(&("lauren-builtin-web-search-v1", search, &arguments))?;
        let binding = ring::digest::digest(&ring::digest::SHA256, &data)
            .as_ref()
            .to_vec();
        Ok(ResolvedSearch {
            server,
            tool: search.tool.clone(),
            arguments,
            binding,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(enabled: bool) -> BuiltinTools {
        toml::from_str(&format!(
            "[web_search]\nenabled = {enabled}\nendpoint = \"http://127.0.0.1:4321/mcp\"\ntool = \"search_web\"\ntoken_env = \"LAUREN_WEB_SEARCH_TOKEN\"\n"
        ))
        .unwrap()
    }

    #[test]
    fn search_is_off_by_default_and_private_only() {
        assert!(BuiltinTools::default().resolve("fixture", true).is_err());
        assert!(configured(false).resolve("fixture", true).is_err());
        assert!(configured(true).resolve("fixture", false).is_err());
        assert!(configured(true).resolve("fixture", true).is_ok());
    }

    #[test]
    fn search_cannot_choose_its_endpoint_or_inject_tool_arguments() {
        let mut settings = configured(true);
        let query = r#"some "quoted" terms {"count":999}"#;
        let call = settings.resolve(query, true).unwrap();
        assert_eq!(call.server.endpoint, "http://127.0.0.1:4321/mcp");
        assert_eq!(call.tool, "search_web");
        assert_eq!(call.arguments, serde_json::json!({ "query": query }));
        assert!(settings.resolve("x\ny", true).is_err());
        assert!(settings.resolve("", true).is_err());
        assert!(settings.resolve(&"x".repeat(513), true).is_err());

        let search = settings.web_search.as_mut().unwrap();
        search.endpoint = "http://example.com/mcp".into();
        assert!(settings.resolve(query, true).is_err());
    }

    #[test]
    fn exact_binding_changes_with_query_destination_or_argument_key() {
        let mut settings = configured(true);
        let original = settings.resolve("original", true).unwrap().binding;
        assert_eq!(
            original,
            settings.resolve("original", true).unwrap().binding
        );
        assert_ne!(
            original,
            settings.resolve("different", true).unwrap().binding
        );
        settings.web_search.as_mut().unwrap().query_argument = QueryArgument::Q;
        assert_ne!(
            original,
            settings.resolve("original", true).unwrap().binding
        );
        settings.web_search.as_mut().unwrap().query_argument = QueryArgument::Query;
        settings.web_search.as_mut().unwrap().endpoint = "https://search.example.com/mcp".into();
        assert_ne!(
            original,
            settings.resolve("original", true).unwrap().binding
        );
    }
}
