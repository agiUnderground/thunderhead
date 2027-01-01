//! Server-sent-event decoders for the streaming chat completions.
//!
//! Two wire dialects are handled:
//!
//! * the OpenAI SDK's event-stream decoder (`data:` events dispatched on a
//!   blank line, `[DONE]` handling, `error` field detection), used by every
//!   OpenAI-compatible provider (OpenAI, Anthropic-compatible endpoint, Gemini,
//!   MiniMax, Qwen, z.ai);
//! * the DeepSeek SDK's line-oriented decoder (`data: ` prefix, `[DONE]`
//!   marker, partial final line dropped), used by DeepSeek.

use std::io::BufRead;

use serde::Deserialize;
use serde_json::Value;

use crate::provider::{ChatCompletionStreamChoice, ChatCompletionStreamDelta, ChatCompletionStreamResponse};
use crate::LlmError;

/// Which SSE dialect a stream uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamStyle {
    /// The OpenAI SDK's event-stream decoder.
    OpenAi,
    /// The DeepSeek SDK's line-based decoder.
    DeepSeek,
}

/// One decoded SSE event.
struct SseEvent {
    data: Vec<u8>,
}

#[derive(Deserialize)]
struct RawChunk {
    #[serde(default)]
    choices: Vec<RawChunkChoice>,
}

#[derive(Deserialize)]
struct RawChunkChoice {
    #[serde(default)]
    delta: RawDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawDelta {
    #[serde(default)]
    content: String,
}

/// Strip a trailing `\n` (and `\r\n`) like Go's `bufio.ScanLines`.
fn strip_line_ending(mut line: &[u8]) -> &[u8] {
    if line.last() == Some(&b'\n') {
        line = &line[..line.len() - 1];
    }
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    line
}

/// Trim ASCII whitespace (`bytes.TrimSpace` for SSE payloads).
fn trim_ascii(mut s: &[u8]) -> &[u8] {
    while let Some(first) = s.first() {
        if first.is_ascii_whitespace() {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(last) = s.last() {
        if last.is_ascii_whitespace() {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

/// Incremental decoder for one provider stream.
pub(crate) struct SseDecoder<R: BufRead> {
    reader: Option<R>,
    style: StreamStyle,
    done: bool,
}

impl<R: BufRead> SseDecoder<R> {
    /// Wrap a byte stream using the given dialect.
    pub(crate) fn new(reader: R, style: StreamStyle) -> SseDecoder<R> {
        SseDecoder { reader: Some(reader), style, done: false }
    }

    /// Release the underlying stream.
    pub(crate) fn close(&mut self) {
        self.reader = None;
        self.done = true;
    }

    /// Decode the next chunk, or [`LlmError::Eof`] once the stream is over.
    pub(crate) fn next_chunk(&mut self) -> Result<ChatCompletionStreamResponse, LlmError> {
        match self.style {
            StreamStyle::OpenAi => self.next_chunk_openai(),
            StreamStyle::DeepSeek => self.next_chunk_deepseek(),
        }
    }

    fn read_error(e: std::io::Error) -> LlmError {
        LlmError::Http(format!("error reading from stream: {e}"))
    }

    /// Read one SSE event (the OpenAI SDK's `eventStreamDecoder.Next`).
    fn next_event(&mut self) -> Result<Option<SseEvent>, LlmError> {
        let Some(reader) = self.reader.as_mut() else { return Ok(None) };
        let mut data: Vec<u8> = Vec::new();
        loop {
            let mut line = Vec::new();
            let n = reader.read_until(b'\n', &mut line).map_err(Self::read_error)?;
            if n == 0 {
                // An event is only dispatched on a blank line; an unterminated
                // trailing event is dropped like the Go decoder does.
                return Ok(None);
            }
            let line = strip_line_ending(&line);
            if line.is_empty() {
                return Ok(Some(SseEvent { data }));
            }
            let (name, value) = match line.iter().position(|&b| b == b':') {
                Some(i) => (&line[..i], &line[i + 1..]),
                None => (line, &[][..]),
            };
            // Consume an optional space after the colon.
            let value = match value.first() {
                Some(b' ') => &value[1..],
                _ => value,
            };
            match name {
                // An empty name is a comment line and is ignored.
                b"" => continue,
                b"event" => {}
                b"data" => {
                    data.extend_from_slice(value);
                    data.push(b'\n');
                }
                _ => {}
            }
        }
    }

    fn next_chunk_openai(&mut self) -> Result<ChatCompletionStreamResponse, LlmError> {
        loop {
            if self.done {
                return Err(LlmError::Eof);
            }
            let Some(event) = self.next_event()? else {
                self.done = true;
                return Err(LlmError::Eof);
            };
            if event.data.starts_with(b"[DONE]") {
                self.done = true;
                return Err(LlmError::Eof);
            }
            let value: Value = serde_json::from_slice(&event.data)
                .map_err(|e| LlmError::Decode(format!("failed to decode stream chunk: {e}")))?;
            if let Some(err) = value.get("error") {
                return Err(LlmError::StreamError(crate::http::json_value_text(err)));
            }
            let chunk: RawChunk = serde_json::from_value(value)
                .map_err(|e| LlmError::Decode(format!("failed to decode stream chunk: {e}")))?;
            if chunk.choices.is_empty() {
                self.done = true;
                return Err(LlmError::Eof);
            }
            let mut result = ChatCompletionStreamResponse::default();
            for choice in chunk.choices {
                if !choice.delta.content.is_empty() {
                    result.choices.push(ChatCompletionStreamChoice {
                        delta: ChatCompletionStreamDelta { content: choice.delta.content },
                    });
                }
                if choice.finish_reason.as_deref().is_some_and(|r| !r.is_empty()) {
                    // Go returns the partial result together with io.EOF; the
                    // chunk is handed out now and the next call reports EOF.
                    self.done = true;
                    return Ok(result);
                }
            }
            return Ok(result);
        }
    }

    fn next_chunk_deepseek(&mut self) -> Result<ChatCompletionStreamResponse, LlmError> {
        loop {
            if self.done {
                return Err(LlmError::Eof);
            }
            let Some(reader) = self.reader.as_mut() else {
                self.done = true;
                return Err(LlmError::Eof);
            };
            let mut line = Vec::new();
            let n = reader.read_until(b'\n', &mut line).map_err(Self::read_error)?;
            if n == 0 {
                self.done = true;
                return Err(LlmError::Eof);
            }
            if line.last() != Some(&b'\n') {
                // deepseek-go's ReadBytes reports EOF together with a partial
                // line and Recv drops it.
                self.done = true;
                return Err(LlmError::Eof);
            }
            let stripped = line.strip_prefix(b"data: ").unwrap_or(&line);
            let payload = trim_ascii(stripped);
            if payload.is_empty() {
                continue;
            }
            if payload == b"[DONE]" {
                self.done = true;
                return Err(LlmError::Eof);
            }
            let chunk: RawChunk = serde_json::from_slice(payload).map_err(|e| {
                LlmError::Api(format!(
                    "deepseek: invalid request: failed to decode stream response: {e}"
                ))
            })?;
            return Ok(ChatCompletionStreamResponse {
                choices: chunk
                    .choices
                    .into_iter()
                    .map(|c| ChatCompletionStreamChoice {
                        delta: ChatCompletionStreamDelta { content: c.delta.content },
                    })
                    .collect(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn openai_chunks(input: &str) -> Vec<String> {
        let mut dec = SseDecoder::new(Cursor::new(input.as_bytes().to_vec()), StreamStyle::OpenAi);
        let mut out = Vec::new();
        loop {
            match dec.next_chunk() {
                Ok(chunk) => {
                    for c in chunk.choices {
                        out.push(c.delta.content);
                    }
                }
                Err(LlmError::Eof) => break,
                Err(e) => panic!("unexpected error: {e}"),
            }
        }
        out
    }

    #[test]
    fn openai_stream_collects_delta_content() {
        let sse = "\
: keep-alive
data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}

data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}

data: {\"choices\":[{\"delta\":{\"content\":\"!\"},\"finish_reason\":\"stop\"}]}

data: [DONE]

";
        assert_eq!(openai_chunks(sse), vec!["Hel", "lo", "!"]);
    }

    #[test]
    fn openai_stream_finish_reason_returns_partial_chunk() {
        let sse = "\
data: {\"choices\":[{\"delta\":{\"content\":\"a\"},\"finish_reason\":\"stop\"},{\"delta\":{\"content\":\"b\"}}]}

";
        assert_eq!(openai_chunks(sse), vec!["a"]);
    }

    #[test]
    fn openai_stream_reports_error_field() {
        let sse = "\
data: {\"error\":{\"message\":\"boom\"}}

";
        let mut dec = SseDecoder::new(Cursor::new(sse.as_bytes().to_vec()), StreamStyle::OpenAi);
        let err = dec.next_chunk().expect_err("expected stream error");
        assert!(matches!(err, LlmError::StreamError(_)), "got {err:?}");
        assert!(err.to_string().contains("boom"), "{err}");
    }

    #[test]
    fn openai_stream_empty_choices_ends_stream() {
        let sse = "data: {\"choices\":[]}\n\n";
        let mut dec = SseDecoder::new(Cursor::new(sse.as_bytes().to_vec()), StreamStyle::OpenAi);
        assert!(matches!(dec.next_chunk(), Err(LlmError::Eof)));
    }

    #[test]
    fn deepseek_stream_parses_lines_and_done() {
        let sse = "\
data: {\"choices\":[{\"delta\":{\"content\":\"He\"}}]}

data: {\"choices\":[{\"delta\":{\"content\":\"y\"},\"finish_reason\":\"stop\"}]}

data: [DONE]

";
        let mut dec = SseDecoder::new(Cursor::new(sse.as_bytes().to_vec()), StreamStyle::DeepSeek);
        let first = dec.next_chunk().expect("first chunk");
        assert_eq!(first.choices.len(), 1);
        assert_eq!(first.choices[0].delta.content, "He");
        let second = dec.next_chunk().expect("second chunk");
        assert_eq!(second.choices[0].delta.content, "y");
        // DeepSeek's Recv does not end on finish_reason, only on [DONE].
        assert!(matches!(dec.next_chunk(), Err(LlmError::Eof)));
    }

    #[test]
    fn deepseek_stream_drops_partial_trailing_line() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}";
        let mut dec = SseDecoder::new(Cursor::new(sse.as_bytes().to_vec()), StreamStyle::DeepSeek);
        assert_eq!(dec.next_chunk().expect("first").choices[0].delta.content, "a");
        assert!(matches!(dec.next_chunk(), Err(LlmError::Eof)));
    }
}
