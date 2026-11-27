use std::{
    collections::BTreeMap,
    pin::Pin,
    task::{Context, Poll},
};

use bytes::Bytes;
use futures_core::Stream;
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::Value;

use crate::{ChatChunk, Error, Response, Result, client::request_id};

/// An SSE frame. Unknown event kinds and their fields are retained.
#[derive(Debug, Deserialize)]
pub struct ResponseEvent {
    #[serde(rename = "type")]
    pub kind: String,
    pub sequence_number: Option<u64>,
    pub delta: Option<String>,
    pub response: Option<Response>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl ResponseEvent {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "response.completed" | "response.failed" | "response.incomplete"
        )
    }
}

/// An incremental API stream. Capture its request ID as soon as it opens.
pub struct EventStream<T> {
    pub request_id: Option<String>,
    inner: Pin<Box<dyn Stream<Item = Result<T>> + Send>>,
}

impl<T> Stream for EventStream<T> {
    type Item = Result<T>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

/// Incremental Responses events, including the terminal response snapshot.
pub type ResponseStream = EventStream<ResponseEvent>;

impl ResponseStream {
    pub(crate) fn new(response: reqwest::Response) -> Result<Self> {
        let reader = Reader::new(response)?;
        let request_id = reader.request_id.clone();
        let inner = Box::pin(stream::try_unfold(reader, |mut reader| async {
            if reader.finished {
                return Ok(None);
            }
            let data = reader.next_frame().await?;
            let event: ResponseEvent =
                serde_json::from_slice(&data).map_err(|e| reader.invalid(e.to_string()))?;
            reader.finished = event.is_terminal();
            if reader.finished && event.response.is_none() {
                return Err(reader.invalid("Terminal event is missing the response snapshot"));
            }
            Ok(Some((event, reader)))
        }));
        Ok(Self { request_id, inner })
    }

    pub async fn next_event(&mut self) -> Result<Option<ResponseEvent>> {
        self.next().await.transpose()
    }
}

/// Incremental Chat Completions chunks. Only the explicit `[DONE]` marker ends
/// the stream successfully. Error frames after HTTP 200 retain the request ID.
pub type ChatStream = EventStream<ChatChunk>;

impl ChatStream {
    pub(crate) fn from_chat(response: reqwest::Response) -> Result<Self> {
        let reader = Reader::new(response)?;
        let request_id = reader.request_id.clone();
        let inner = Box::pin(stream::try_unfold(reader, |mut reader| async {
            let data = reader.next_frame().await?;
            if data == b"[DONE]" {
                return Ok(None);
            }
            #[derive(Deserialize)]
            #[serde(untagged)]
            enum Frame {
                Failed { error: Failure },
                Chunk(ChatChunk),
            }
            #[derive(Deserialize)]
            struct Failure {
                code: String,
                message: String,
                request_id: Option<String>,
            }

            match serde_json::from_slice(&data).map_err(|e| reader.invalid(e.to_string()))? {
                Frame::Chunk(chunk) => Ok(Some((chunk, reader))),
                Frame::Failed { error } => Err(Error::StreamFailure {
                    code: error.code,
                    message: error.message,
                    request_id: reader.request_id.or(error.request_id),
                }),
            }
        }));
        Ok(Self { request_id, inner })
    }

    pub async fn next_chunk(&mut self) -> Result<Option<ChatChunk>> {
        self.next().await.transpose()
    }
}

struct Reader {
    response: reqwest::Response,
    request_id: Option<String>,
    chunk: Bytes,
    line: Vec<u8>,
    data: Vec<u8>,
    skip_lf: bool,
    first_line: bool,
    finished: bool,
}

impl Reader {
    fn new(response: reqwest::Response) -> Result<Self> {
        let request_id = request_id(&response);
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("text/event-stream")
        {
            return Err(Error::Protocol {
                message: "Expected text/event-stream".into(),
                request_id,
            });
        }
        Ok(Self {
            response,
            request_id,
            chunk: Bytes::new(),
            line: Vec::new(),
            data: Vec::new(),
            skip_lf: false,
            first_line: true,
            finished: false,
        })
    }

    fn invalid(&self, message: impl Into<String>) -> Error {
        Error::Protocol {
            message: message.into(),
            request_id: self.request_id.clone(),
        }
    }

    async fn next_frame(&mut self) -> Result<Vec<u8>> {
        const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
        loop {
            if self.chunk.is_empty() {
                self.chunk = self
                    .response
                    .chunk()
                    .await
                    .map_err(|source| Error::Transport {
                        source,
                        request_id: self.request_id.clone(),
                    })?
                    .ok_or_else(|| Error::Interrupted {
                        request_id: self.request_id.clone(),
                    })?;
                if self.chunk.is_empty() {
                    continue;
                }
            }
            if self.skip_lf {
                self.skip_lf = false;
                if self.chunk[0] == b'\n' {
                    self.chunk = self.chunk.slice(1..);
                    continue;
                }
            }
            let end = self.chunk.iter().position(|b| *b == b'\r' || *b == b'\n');
            let len = end.unwrap_or(self.chunk.len());
            if self.data.len() + self.line.len() + len > MAX_FRAME_BYTES {
                return Err(self.invalid("SSE frame exceeds 16 MiB"));
            }
            self.line.extend_from_slice(&self.chunk.split_to(len));
            if end.is_none() {
                continue;
            }

            self.skip_lf = self.chunk[0] == b'\r';
            self.chunk = self.chunk.slice(1..);
            let mut line = self.line.as_slice();
            if self.first_line {
                self.first_line = false;
                line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
            }
            if line.is_empty() && !self.data.is_empty() {
                self.line.clear();
                self.data.pop(); // Strip the final SSE data-line separator.
                return Ok(std::mem::take(&mut self.data));
            }
            if line == b"data" || line.starts_with(b"data:") {
                let data = line.strip_prefix(b"data:").unwrap_or(b"");
                self.data
                    .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                self.data.push(b'\n');
            }
            self.line.clear();
        }
    }
}
