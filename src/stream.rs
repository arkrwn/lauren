use anyhow::{Result, ensure};
use serde_json::Value;

const MAX_FRAME: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Delta(String),
    Done,
}

pub struct Decoder {
    buffer: Vec<u8>,
    data: Vec<u8>,
    anthropic: bool,
    complete: bool,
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
        }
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
