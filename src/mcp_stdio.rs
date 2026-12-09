//! Stdio MCP is for executables explicitly trusted by the OS operator.
//! The direct child runs with Lauren's OS permissions; this is not an OS
//! sandbox and does not manage grandchildren. No browser, model, or MCP
//! response may choose an executable, its arguments, or its environment.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{Semaphore, SemaphorePermit},
    time::timeout,
};

const MAX_FRAME: usize = 64 * 1024;
const MAX_READ_BYTES: usize = 256 * 1024;
const MAX_READ_FRAMES: usize = 32;
const MAX_ARGS: usize = 32;
const MAX_ENV: usize = 16;
const OPERATION_TIMEOUT: Duration = Duration::from_secs(15);
static CHILD_SLOTS: Semaphore = Semaphore::const_new(8);

pub(crate) struct Session {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _slot: SemaphorePermit<'static>,
    ready: bool,
}

impl Session {
    pub(crate) fn start(program: &Path, args: &[String], env: &[(String, String)]) -> Result<Self> {
        ensure!(
            program.is_absolute()
                && program.as_os_str().as_encoded_bytes().len() <= 4096
                && !program.as_os_str().as_encoded_bytes().contains(&0),
            "MCP stdio requires an absolute executable path."
        );
        ensure!(
            args.len() <= MAX_ARGS
                && args
                    .iter()
                    .all(|arg| arg.len() <= 4096 && !arg.as_bytes().contains(&0)),
            "Invalid MCP stdio arguments."
        );
        ensure!(
            env.len() <= MAX_ENV,
            "Too many MCP stdio environment values."
        );
        let mut names = HashSet::new();
        for (name, value) in env {
            ensure!(
                valid_env_name(name) && names.insert(name),
                "Invalid MCP stdio environment name."
            );
            ensure!(
                !value.is_empty() && value.len() <= 8192 && !value.as_bytes().contains(&0),
                "Invalid MCP stdio environment value."
            );
        }
        let _runtime =
            tokio::runtime::Handle::try_current().context("MCP stdio runtime unavailable.")?;
        let slot = CHILD_SLOTS
            .try_acquire()
            .context("Too many MCP stdio sessions.")?;
        let mut child = Command::new(program)
            .args(args)
            .current_dir("/")
            .env_clear()
            .envs(env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| anyhow::anyhow!("Could not start the configured MCP stdio executable."))?;
        let input = child.stdin.take().context("MCP stdio stdin unavailable.")?;
        let output = BufReader::new(
            child
                .stdout
                .take()
                .context("MCP stdio stdout unavailable.")?,
        );
        Ok(Self {
            child,
            input,
            output,
            _slot: slot,
            ready: true,
        })
    }

    pub(crate) async fn notify(&mut self, message: Value) -> Result<()> {
        ensure!(
            message.get("id").is_none(),
            "Invalid MCP stdio notification."
        );
        self.require_ready()?;
        self.ready = false;
        let result = timeout(OPERATION_TIMEOUT, self.send(message)).await;
        self.finish(result)
    }

    pub(crate) async fn request(&mut self, message: Value, id: u64) -> Result<Value> {
        ensure!(
            message.get("id").and_then(Value::as_u64) == Some(id),
            "Invalid MCP stdio request."
        );
        self.require_ready()?;
        self.ready = false;
        let result = timeout(OPERATION_TIMEOUT, async {
            self.send(message).await?;
            self.receive(id).await
        })
        .await;
        self.finish(result)
    }

    fn require_ready(&mut self) -> Result<()> {
        if !self.ready {
            let _ = self.child.start_kill();
            bail!("MCP stdio session is no longer available.");
        }
        Ok(())
    }

    fn finish<T>(
        &mut self,
        result: std::result::Result<Result<T>, tokio::time::error::Elapsed>,
    ) -> Result<T> {
        match result {
            Ok(Ok(value)) => {
                self.ready = true;
                Ok(value)
            }
            Ok(Err(error)) => {
                let _ = self.child.start_kill();
                Err(error)
            }
            Err(_) => {
                let _ = self.child.start_kill();
                bail!("MCP stdio operation timed out.")
            }
        }
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        ensure!(
            message["jsonrpc"] == "2.0" && message["method"].as_str().is_some(),
            "Invalid MCP stdio method."
        );
        let mut frame =
            serde_json::to_vec(&message).context("Could not encode MCP stdio request.")?;
        ensure!(
            frame.len() < MAX_FRAME,
            "MCP stdio request frame is too large."
        );
        frame.push(b'\n');
        self.input
            .write_all(&frame)
            .await
            .map_err(|_| anyhow::anyhow!("Could not write MCP stdio request."))?;
        self.input
            .flush()
            .await
            .map_err(|_| anyhow::anyhow!("Could not flush MCP stdio request."))
    }

    async fn receive(&mut self, id: u64) -> Result<Value> {
        let mut total = 0;
        let mut frame = Vec::new();
        for _ in 0..MAX_READ_FRAMES {
            frame.clear();
            read_frame(&mut self.output, &mut frame).await?;
            total += frame.len();
            ensure!(total <= MAX_READ_BYTES, "MCP stdio response is too large.");
            let mut response: Value = serde_json::from_slice(&frame)
                .map_err(|_| anyhow::anyhow!("MCP stdio returned an invalid JSON message."))?;
            ensure!(
                response["jsonrpc"] == "2.0",
                "Invalid MCP stdio JSON-RPC version."
            );
            if response.get("id").is_none() && response["method"].as_str().is_some() {
                // Notifications may share stdout. Server-initiated RPCs are not supported.
                continue;
            }
            ensure!(
                response.get("id").and_then(Value::as_u64) == Some(id),
                "Unexpected MCP stdio response ID."
            );
            ensure!(
                response.get("error").is_none(),
                "MCP stdio returned an error."
            );
            ensure!(
                response.get("result").is_some_and(Value::is_object),
                "MCP stdio response omitted a result object."
            );
            return Ok(response["result"].take());
        }
        bail!("Too many MCP stdio response messages.")
    }
}

async fn read_frame(
    output: &mut (impl tokio::io::AsyncBufRead + Unpin),
    frame: &mut Vec<u8>,
) -> Result<()> {
    loop {
        let bytes = output
            .fill_buf()
            .await
            .map_err(|_| anyhow::anyhow!("Could not read MCP stdio response."))?;
        ensure!(
            !bytes.is_empty(),
            "MCP stdio closed before a complete response."
        );
        let end = bytes.iter().position(|&b| b == b'\n');
        let consumed = end.map_or(bytes.len(), |i| i + 1);
        ensure!(
            frame.len() + consumed <= MAX_FRAME,
            "MCP stdio response frame is too large."
        );
        frame.extend_from_slice(&bytes[..consumed]);
        output.consume(consumed);
        if end.is_some() {
            return Ok(());
        }
    }
}

fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !name.starts_with("LD_")
        && !name.starts_with("DYLD_")
        && !matches!(
            name,
            "ENV"
                | "BASH_ENV"
                | "PATH"
                | "HOME"
                | "SHELLOPTS"
                | "IFS"
                | "PYTHONPATH"
                | "PYTHONHOME"
                | "PERL5LIB"
                | "NODE_OPTIONS"
                | "NODE_PATH"
                | "RUBYOPT"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(script: &str, argument: &str, env: &[(String, String)]) -> Session {
        // Test fixture only: the shell script and its positional parameter are
        // constants in this test, not portal or model input.
        Session::start(
            Path::new("/bin/sh"),
            &[
                "-c".into(),
                script.into(),
                "mcp-fixture".into(),
                argument.into(),
            ],
            env,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn mcp_stdio_keeps_args_literal_and_does_not_inherit_environment() {
        let mut session = fixture(
            r#"
            IFS= read -r notification || exit 1
            IFS= read -r request || exit 1
            [ "$1" = '$(false)' ] && [ -z "${HOME+x}" ] && [ "$FIXTURE_VALUE" = "yes" ] || exit 1
            printf '%s\n' '{"jsonrpc":"2.0","method":"notice"}'
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"ok":true}}'
        "#,
            "$(false)",
            &[("FIXTURE_VALUE".into(), "yes".into())],
        );
        session
            .notify(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await
            .unwrap();
        let reply = session
            .request(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), 1)
            .await
            .unwrap();
        assert_eq!(reply, json!({"ok":true}));
    }

    #[tokio::test]
    async fn mcp_stdio_rejects_oversized_frames_without_echoing_output() {
        let mut session = fixture(
            r#"
            IFS= read -r request || exit 1
            i=0
            while [ "$i" -lt 70 ]; do
                printf '%01024d' 0
                i=$((i+1))
            done
            printf '\n'
        "#,
            "",
            &[],
        );
        let error = session
            .request(json!({"jsonrpc":"2.0","id":1,"method":"initialize"}), 1)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "MCP stdio response frame is too large.");
    }

    #[tokio::test]
    async fn mcp_stdio_rejects_invalid_program_and_reserved_environment() {
        assert!(Session::start(Path::new("relative"), &[], &[]).is_err());
        assert!(
            Session::start(
                Path::new("/bin/sh"),
                &[],
                &[("LD_PRELOAD".into(), "no".into())]
            )
            .is_err()
        );
    }
}
