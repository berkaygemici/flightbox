//! Sentry envelope format: <https://develop.sentry.dev/sdk/data-model/envelopes/>.
//!
//! An envelope is a JSON header line followed by items. Each item is a JSON header line and a
//! payload. With an explicit `length` header the payload is exactly that many bytes (it may contain
//! newlines); without one it runs to the next `\n` or the end of the input. Every header and every
//! payload must be followed by `\n` or the end of the input. Parsing rules follow Relay
//! (`relay-server/src/envelope/mod.rs` and `envelope/item/mod.rs`, `require_termination`).

use bytes::Bytes;
use serde_json::{Map, Value};

/// Upper bound on items per envelope, so one request cannot allocate without limit.
pub const MAX_ITEMS: usize = 1000;

#[derive(Debug, thiserror::Error)]
pub enum EnvelopeError {
    #[error("missing envelope header")]
    MissingHeader,
    #[error("invalid envelope header: {0}")]
    InvalidHeader(serde_json::Error),
    #[error("invalid item header: {0}")]
    InvalidItemHeader(serde_json::Error),
    #[error("header or payload is not followed by a newline")]
    MissingNewline,
    #[error("item payload is shorter than its declared length")]
    UnexpectedEof,
    #[error("item header has no type")]
    MissingItemType,
    #[error("too many items")]
    TooManyItems,
}

#[derive(Debug, Clone)]
pub struct Envelope {
    pub headers: Map<String, Value>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub headers: Map<String, Value>,
    pub payload: Bytes,
}

impl Item {
    pub fn new(ty: &str, payload: impl Into<Bytes>) -> Self {
        let mut headers = Map::new();
        headers.insert("type".into(), Value::String(ty.into()));
        Item {
            headers,
            payload: payload.into(),
        }
    }

    pub fn ty(&self) -> &str {
        self.headers.get("type").and_then(Value::as_str).unwrap_or("")
    }

    pub fn header_str(&self, key: &str) -> Option<&str> {
        self.headers.get(key).and_then(Value::as_str)
    }

    pub fn filename(&self) -> Option<&str> {
        self.header_str("filename")
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header_str("content_type")
    }

    /// `attachment_type` of an attachment item; Sentry's default is `event.attachment`.
    pub fn attachment_type(&self) -> &str {
        self.header_str("attachment_type").unwrap_or("event.attachment")
    }

    pub fn with_header(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.headers.insert(key.into(), value.into());
        self
    }
}

impl Envelope {
    pub fn new(headers: Map<String, Value>) -> Self {
        Envelope {
            headers,
            items: Vec::new(),
        }
    }

    pub fn event_id(&self) -> Option<&str> {
        self.headers.get("event_id").and_then(Value::as_str)
    }

    /// The DSN the SDK put into the envelope header, if any.
    pub fn dsn(&self) -> Option<&str> {
        self.headers.get("dsn").and_then(Value::as_str)
    }

    pub fn parse(bytes: Bytes) -> Result<Envelope, EnvelopeError> {
        let (headers, mut offset) = parse_header(&bytes, 0, true)?;
        let headers = match headers {
            Value::Object(m) => m,
            _ => {
                return Err(EnvelopeError::InvalidHeader(serde::de::Error::custom(
                    "envelope header is not an object",
                )));
            }
        };
        let mut items = Vec::new();
        while offset < bytes.len() {
            // Tolerate trailing whitespace after the last item (some clients end with "\n\n").
            if bytes[offset..].iter().all(|b| b.is_ascii_whitespace()) {
                break;
            }
            let (item, next) = parse_item(&bytes, offset)?;
            items.push(item);
            if items.len() > MAX_ITEMS {
                return Err(EnvelopeError::TooManyItems);
            }
            offset = next;
        }
        Ok(Envelope { headers, items })
    }

    pub fn to_vec(&self) -> Vec<u8> {
        let mut out = serde_json::to_vec(&self.headers).expect("map serializes");
        out.push(b'\n');
        for item in &self.items {
            let mut headers = item.headers.clone();
            headers.insert("length".into(), Value::from(item.payload.len()));
            out.extend(serde_json::to_vec(&headers).expect("map serializes"));
            out.push(b'\n');
            out.extend_from_slice(&item.payload);
            out.push(b'\n');
        }
        out
    }
}

/// Parses one JSON header starting at `offset`; returns it and the offset just past its newline.
fn parse_header(bytes: &[u8], offset: usize, envelope: bool) -> Result<(Value, usize), EnvelopeError> {
    let slice = &bytes[offset..];
    let mut stream = serde_json::Deserializer::from_slice(slice).into_iter::<Value>();
    let value = match stream.next() {
        None if envelope => return Err(EnvelopeError::MissingHeader),
        None => return Err(EnvelopeError::UnexpectedEof),
        Some(Err(e)) if envelope => return Err(EnvelopeError::InvalidHeader(e)),
        Some(Err(e)) => return Err(EnvelopeError::InvalidItemHeader(e)),
        Some(Ok(v)) => v,
    };
    let end = stream.byte_offset();
    require_termination(slice, end)?;
    Ok((value, offset + end + 1))
}

fn parse_item(bytes: &Bytes, offset: usize) -> Result<(Item, usize), EnvelopeError> {
    let (headers, payload_start) = parse_header(bytes, offset, false)?;
    let headers = match headers {
        Value::Object(m) => m,
        _ => {
            return Err(EnvelopeError::InvalidItemHeader(serde::de::Error::custom(
                "item header is not an object",
            )));
        }
    };
    if !headers.get("type").is_some_and(Value::is_string) {
        return Err(EnvelopeError::MissingItemType);
    }
    // The last header may end at EOF without a newline.
    let payload_start = payload_start.min(bytes.len());
    let length = match headers.get("length") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| {
            EnvelopeError::InvalidItemHeader(serde::de::Error::custom("length is not an integer"))
        })? as usize),
    };
    let payload_end = match length {
        Some(len) => {
            let end = payload_start.checked_add(len).ok_or(EnvelopeError::UnexpectedEof)?;
            if bytes.len() < end {
                return Err(EnvelopeError::UnexpectedEof);
            }
            require_termination(bytes, end)?;
            end
        }
        None => match bytes[payload_start..].iter().position(|b| *b == b'\n') {
            Some(rel) => payload_start + rel,
            None => bytes.len(),
        },
    };
    let mut headers = headers;
    headers.remove("length");
    Ok((
        Item {
            headers,
            payload: bytes.slice(payload_start..payload_end),
        },
        payload_end + 1,
    ))
}

fn require_termination(slice: &[u8], offset: usize) -> Result<(), EnvelopeError> {
    match slice.get(offset) {
        Some(b'\n') | None => Ok(()),
        Some(_) => Err(EnvelopeError::MissingNewline),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &[u8]) -> Result<Envelope, EnvelopeError> {
        Envelope::parse(Bytes::copy_from_slice(s))
    }

    // The examples below are the ones in https://develop.sentry.dev/sdk/data-model/envelopes/.

    #[test]
    fn two_items_with_lengths() {
        let raw = b"{\"event_id\":\"9ec79c33ec9942ab8353589fcb2e04dc\",\"dsn\":\"https://e12d836b15bb49d7bbf99e64295d995b:@sentry.io/42\"}\n\
{\"type\":\"attachment\",\"length\":10,\"content_type\":\"text/plain\",\"filename\":\"hello.txt\"}\n\
\xef\xbb\xbfHello\r\n\n\
{\"type\":\"event\",\"length\":41,\"content_type\":\"application/json\",\"filename\":\"application.log\"}\n\
{\"message\":\"hello world\",\"level\":\"error\"}\n";
        let env = parse(raw).unwrap();
        assert_eq!(env.event_id(), Some("9ec79c33ec9942ab8353589fcb2e04dc"));
        assert_eq!(env.items.len(), 2);
        assert_eq!(env.items[0].ty(), "attachment");
        assert_eq!(&env.items[0].payload[..], b"\xef\xbb\xbfHello\r\n");
        assert_eq!(env.items[0].filename(), Some("hello.txt"));
        assert_eq!(env.items[1].ty(), "event");
        assert_eq!(&env.items[1].payload[..], b"{\"message\":\"hello world\",\"level\":\"error\"}");
    }

    #[test]
    fn no_trailing_newline() {
        let raw = b"{\"event_id\":\"9ec79c33ec9942ab8353589fcb2e04dc\"}\n\
{\"type\":\"attachment\",\"length\":10}\n\
helloworld";
        let env = parse(raw).unwrap();
        assert_eq!(&env.items[0].payload[..], b"helloworld");
    }

    #[test]
    fn implicit_length_runs_to_newline() {
        let raw = b"{}\n{\"type\":\"session\"}\n{\"started\":\"2020-02-07T14:16:00Z\"}\n{\"type\":\"attachment\"}\nabc";
        let env = parse(raw).unwrap();
        assert_eq!(env.items.len(), 2);
        assert_eq!(&env.items[0].payload[..], b"{\"started\":\"2020-02-07T14:16:00Z\"}");
        assert_eq!(&env.items[1].payload[..], b"abc");
    }

    #[test]
    fn empty_payloads() {
        let raw = b"{\"event_id\":\"9ec79c33ec9942ab8353589fcb2e04dc\"}\n\
{\"type\":\"attachment\",\"length\":0}\n\n\
{\"type\":\"attachment\",\"length\":0}\n\n";
        let env = parse(raw).unwrap();
        assert_eq!(env.items.len(), 2);
        assert!(env.items.iter().all(|i| i.payload.is_empty()));
    }

    #[test]
    fn empty_implicit_payload_at_eof() {
        let raw = b"{}\n{\"type\":\"attachment\"}\n";
        let env = parse(raw).unwrap();
        assert_eq!(env.items.len(), 1);
        assert!(env.items[0].payload.is_empty());
    }

    #[test]
    fn header_only() {
        let env = parse(b"{\"event_id\":\"9ec79c33ec9942ab8353589fcb2e04dc\"}").unwrap();
        assert!(env.items.is_empty());
        let env = parse(b"{}\n").unwrap();
        assert!(env.items.is_empty());
    }

    #[test]
    fn payload_with_newlines_and_length() {
        let raw = b"{}\n{\"type\":\"attachment\",\"length\":5}\na\nb\nc\n";
        let env = parse(raw).unwrap();
        assert_eq!(&env.items[0].payload[..], b"a\nb\nc");
    }

    #[test]
    fn rejects_short_payload() {
        let raw = b"{}\n{\"type\":\"attachment\",\"length\":50}\nshort\n";
        assert!(matches!(parse(raw), Err(EnvelopeError::UnexpectedEof)));
    }

    #[test]
    fn rejects_missing_newline_after_payload() {
        let raw = b"{}\n{\"type\":\"attachment\",\"length\":2}\nabc\n";
        assert!(matches!(parse(raw), Err(EnvelopeError::MissingNewline)));
    }

    #[test]
    fn rejects_garbage_header() {
        assert!(matches!(parse(b"not json\n"), Err(EnvelopeError::InvalidHeader(_))));
        assert!(matches!(parse(b""), Err(EnvelopeError::MissingHeader)));
    }

    #[test]
    fn rejects_item_without_type() {
        let raw = b"{}\n{\"length\":2}\nab\n";
        assert!(matches!(parse(raw), Err(EnvelopeError::MissingItemType)));
    }

    #[test]
    fn roundtrip() {
        let raw = b"{\"event_id\":\"9ec79c33ec9942ab8353589fcb2e04dc\"}\n\
{\"type\":\"attachment\",\"length\":5,\"filename\":\"a.txt\"}\na\nb\nc\n\
{\"type\":\"event\"}\n{\"level\":\"error\"}\n";
        let env = parse(raw).unwrap();
        let again = Envelope::parse(Bytes::from(env.to_vec())).unwrap();
        assert_eq!(again.items.len(), 2);
        assert_eq!(&again.items[0].payload[..], b"a\nb\nc");
        assert_eq!(again.items[0].filename(), Some("a.txt"));
        assert_eq!(&again.items[1].payload[..], b"{\"level\":\"error\"}");
    }
}
