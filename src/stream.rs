use anyhow::{Result, ensure};
use serde_json::Value;

const MAX_FRAME: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Delta(String),
    Done,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Usage {
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
}
impl Usage {
    pub(crate) fn observe(&mut self, value: &Value, anthropic: bool) {
        let (input, output) = if anthropic {
            ("input_tokens", "output_tokens")
        } else {
            ("prompt_tokens", "completion_tokens")
        };
        let reported = |name: &str| value[name].as_u64().and_then(|n| u32::try_from(n).ok());
        self.input_tokens = reported(input).or(self.input_tokens);
        self.output_tokens = reported(output).or(self.output_tokens);
    }

    pub fn available(self) -> Option<Self> {
        (self.input_tokens.is_some() || self.output_tokens.is_some()).then_some(self)
    }
}

pub struct Decoder {
    buffer: Vec<u8>,
    data: Vec<u8>,
    anthropic: bool,
    complete: bool,
    usage: Usage,
}
impl Decoder {
    pub fn openai() -> Self {
        Self::new(false)
    }
    pub fn anthropic() -> Self {
        Self::new(true)
    }
    fn new(anthropic: bool) -> Self {
        Self {
            buffer: Vec::new(),
            data: Vec::new(),
            anthropic,
            complete: false,
            usage: Usage::default(),
        }
    }
    pub fn usage(&self) -> Usage {
        self.usage
    }

    pub fn complete(&self) -> bool {
        self.complete
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Frame>> {
        let mut frames = Vec::new();
        self.feed(bytes, |frame| {
            frames.push(frame);
            Ok(())
        })?;
        Ok(frames)
    }

    pub fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(Frame) -> Result<()>) -> Result<()> {
        for &byte in bytes {
            if self.complete {
                break;
            }
            if byte != b'\n' {
                ensure!(
                    self.buffer.len() < MAX_FRAME,
                    "provider stream line too large"
                );
                self.buffer.push(byte);
                continue;
            }
            let mut line = std::mem::take(&mut self.buffer);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(value) = line.strip_prefix(b"data:") {
                let value = value.strip_prefix(b" ").unwrap_or(value);
                ensure!(
                    self.data.len() + value.len() < MAX_FRAME,
                    "provider stream event too large"
                );
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value);
            } else if line.is_empty() && !self.data.is_empty() {
                let data = std::mem::take(&mut self.data);
                if let Some(frame) = self.dispatch(&data)? {
                    emit(frame)?;
                }
            }
        }
        Ok(())
    }

    fn dispatch(&mut self, bytes: &[u8]) -> Result<Option<Frame>> {
        if !self.anthropic && bytes == b"[DONE]" {
            self.complete = true;
            return Ok(Some(Frame::Done));
        }
        let v: Value = serde_json::from_slice(bytes)
            .map_err(|_| anyhow::anyhow!("invalid provider stream event"))?;
        ensure!(
            v["error"].is_null() && v["type"] != "error",
            "provider stream failed"
        );
        if self.anthropic {
            match v["type"].as_str() {
                Some("message_start") => self.usage.observe(&v["message"]["usage"], true),
                Some("message_delta") => self.usage.observe(&v["usage"], true),
                _ => {}
            }
        } else {
            self.usage.observe(&v["usage"], false);
        }
        let delta = if self.anthropic {
            if v["type"] == "message_stop" {
                self.complete = true;
                return Ok(Some(Frame::Done));
            }
            match v["type"].as_str() {
                Some("content_block_start") if v["content_block"]["type"] == "text" => {
                    v["content_block"]["text"].as_str()
                }
                Some("content_block_delta") if v["delta"]["type"] == "text_delta" => {
                    v["delta"]["text"].as_str()
                }
                _ => None,
            }
        } else {
            v["choices"][0]["delta"]["content"].as_str()
        };
        Ok(delta
            .filter(|s| !s.is_empty())
            .map(|text| Frame::Delta(text.to_owned())))
    }
}
