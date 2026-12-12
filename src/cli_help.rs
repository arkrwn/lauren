use anyhow::{Result, bail};

const MAIN: &str = r#"Lauren — a self-hosted assistant for terminal and messaging apps

Usage: lauren <COMMAND> [OPTIONS]

Start here
  setup           Create missing starter files and start the web portal
  portal          Manage saved profiles at https://127.0.0.1:35148
  chat            Chat with a saved profile in your terminal
  ask             Send one prompt from stdin; output text or JSON Lines
  chatgpt-plan    Try personal ChatGPT plan access from a local terminal
  acp             Run a text-only Agent Client Protocol endpoint on stdio
  a2a             Serve authenticated text-only Agent2Agent requests locally

Configuration
  bootstrap       Create a private starter profile without opening the portal
  config          Update a model route or set up local vault recovery
  edit            Open the TOML file in your editor and validate it on exit
  check           Validate TOML and referenced files; no network requests
  profiles        List profiles, providers, models and enabled channels

Messaging and maintenance
  run             Start the Slack, Telegram and WhatsApp gateway
  webhook         Receive signed agent messages on loopback
  whatsapp-pair   Pair WhatsApp with a phone number and linking code
  vault           Set or remove a secret without exposing it in shell history
  doctor          Inspect local configuration and channel state offline
  state           Manage persistent profile state and reviewed actions
  backup          Write a private installation snapshot
  restore         Restore a snapshot into a new private directory
  voice           Run opt-in speech and terminal voice commands
  version         Print the installed version
  help            Show this overview or detailed help for a command

Options: -h, --help; --version
Default config: $LAUREN_HOME/lauren.toml or ~/.lauren/lauren.toml.
Before home initialization, ./lauren.toml is accepted as a legacy fallback.

Examples:
  lauren setup
  lauren portal --config ./lauren.toml
  lauren config set personal --model openrouter/free
  lauren chat personal --no-context
  lauren run --config ./lauren.toml

Run lauren COMMAND --help for argument details.
"#;

pub fn show(command: Option<&str>) -> Result<()> {
    let help = match command {
        None | Some("help" | "--help" | "-h") => MAIN,
        Some("portal" | "settings") => {
            "Usage: lauren portal [--config PATH] [--port PORT] [--cert PEM --key PEM]\n       lauren portal --init-cert [--config PATH]\n\nStart the local profile settings portal. Open the private URL printed in the terminal.\n  --config PATH  Settings file; defaults to the usual Lauren config\n  --port PORT    Listen on 127.0.0.1 only (default: 35148)\n  --cert/--key    Use a local PEM certificate chain and private key\n  --init-cert     Create or inspect the default local certificate without listening\nHTTPS is always enabled. Without a supplied certificate, Lauren generates a local one.\nA verified reverse proxy can use --access-socket ABS_PATH --access-origin HTTPS_ORIGIN with --cert and --key.\nAdd --access-team TEAM.cloudflareaccess.com --access-aud AUD_TAG to verify the Cloudflare Access JWT in Lauren too.\nVerified proxy account sign-in: --team-accounts --owner-accounts ABS_DIR --owner-totp-key ABS_FILE; add --owner-bootstrap-key ABS_FILE for a new workspace.\nAccount options: --owner-totp-key ABS_FILE and --owner-passkeys (requires a matching HTTPS certificate). See docs/SETUP.md.\nThe messaging gateway is not started. Press Ctrl+C to stop the portal."
        }
        Some("setup") => {
            "Usage: lauren setup [--config PATH] [--port PORT] [--cert PEM --key PEM]\n\nCreate a starter profile if needed and start browser owner setup (local port 35148 by default).\nOpen the private claim link, create the owner password, protect it with TOTP, and finish model setup in the browser. Existing files are not overwritten. Use --private-bearer only for isolated loopback integrations.\nSee lauren portal --help for optional owner sign-in and verified Access socket flags."
        }
        Some("config") => {
            "Usage: lauren config set PROFILE [--provider NAME] [--model ID] [--key-ref NAME] [--config PATH]\n       lauren config vault-init [--config PATH]\n       lauren config vault-recover [--config PATH]\n       lauren config unlock-file DEST [--config PATH]\n\nUpdate only the specified fields. Key references name environment or vault entries, not the secret itself. See lauren vault --help."
        }
        Some("chat") => {
            "Usage: lauren chat [PROFILE] [--config PATH] [--no-context]\n       lauren chat --quick\n\nOpen a saved profile (default: personal), or start an unsaved OpenRouter chat.\n  --no-context  Don't attach saved memory or knowledge excerpts\nIn chat: /model shows the configured route; /reset clears the current session;\n/remember TEXT saves a note; /quit exits. Use /help for the full list."
        }
        Some("webhook") => {
            "Usage: lauren webhook PROFILE --key-file PATH [--config PATH] [--port PORT]\n\nStart a separate loopback-only endpoint for HMAC-signed text messages. Requires a private 32-byte hex key file. It does not expose the portal or enable tools. See docs/ACP.md for the signing format."
        }
        Some("acp") => {
            "Usage: lauren acp PROFILE [--config PATH]\n\nConnect an ACP v1 client over stdin/stdout. The launcher selects the only profile. Text and cancellation are supported; tools, external MCP servers, filesystem access, and session persistence are disabled. Use the private vault unlock file if the selected profile uses a vault."
        }
        Some("a2a") => {
            "Usage: lauren a2a PROFILE --token-file PATH [--port PORT] [--config PATH] [--tasks]\n\nStart a separate loopback-only Agent2Agent v1.0 JSON-RPC preview on port 35150. Uses an owner-only file containing a random 32-byte hex bearer token. Supports one synchronous text reply with no conversation history, tools, memory or knowledge. --tasks enables short-lived, in-memory task status and local cancellation. See docs/A2A.md."
        }
        Some("chatgpt-plan") => {
            "Usage: lauren chatgpt-plan connect|models|disconnect PRIVATE_DIR\n       lauren chatgpt-plan ask PRIVATE_DIR MODEL < prompt.txt\n\nPersonal local preview. Provide an existing absolute 0700 directory. Open the official sign-in link on the same computer. No API key, remote portal access, or automatic billing fallback. Reconnect when the access token expires."
        }
        Some("ask") => {
            "Usage: lauren ask PROFILE [--config PATH] [--output text|jsonl] < prompt.txt\n\nStream one prompt from stdin; JSON Lines emits delta and completion records."
        }
        Some("run") => {
            "Usage: lauren run [--config PATH]\n\nStart enabled channel adapters. Stop with Ctrl+C and restart after settings changes.\nAn unattended service with a vault needs a private unlock file."
        }
        Some("check") => {
            "Usage: lauren check [--config PATH]\n\nValidate TOML and referenced files without contacting any service."
        }
        Some("doctor") => {
            "Usage: lauren doctor [--config PATH]\n\nInspect configuration, credential references and local channel diagnostics."
        }
        Some("profiles") => {
            "Usage: lauren profiles [--config PATH]\n\nList saved profiles, configured model routes and channel status."
        }
        Some("edit") => {
            "Usage: lauren edit [--config PATH]\n\nOpen settings in $VISUAL or $EDITOR. Validate the result after editing."
        }
        Some("init" | "bootstrap") => {
            "Usage: lauren bootstrap [DIR]\n       lauren init [FILE]\n\nCreate starter files at $LAUREN_HOME or ~/.lauren, or write an example FILE with init."
        }
        Some("whatsapp-pair") => {
            "Usage: lauren whatsapp-pair PROFILE [CONFIG]\n\nLink a saved WhatsApp account interactively. For QR linking, use lauren portal."
        }
        Some("vault") => {
            "Usage: lauren vault set|remove PROFILE KEY_REF [CONFIG]\n\nManage encrypted secrets. Values are prompted, never accepted as command-line arguments."
        }
        Some("backup") => {
            "Usage: lauren backup CONFIG DESTINATION_PARENT\n\nWrite a new private snapshot directory."
        }
        Some("restore") => {
            "Usage: lauren restore SNAPSHOT DESTINATION_PARENT\n\nRestore without overwriting an existing installation."
        }
        Some("state") => {
            "Usage: lauren state <ACTION> ...\n\nManage persistent profile state. See docs/ARCHITECTURE.md#state-and-approvals for actions and examples."
        }
        Some("voice") => {
            "Usage: lauren voice <ACTION> ...\n\nRun opt-in speech commands. See docs/SETUP.md#memory-and-audio for provider and audio options."
        }
        Some("version") => "Usage: lauren version\n\nPrint the installed version.",
        Some(other) => bail!("unknown command {other}; run lauren --help"),
    };
    println!("{}", help.trim_end());
    Ok(())
}
