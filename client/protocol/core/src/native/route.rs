//! A route of the HTTPS API as a request: [`method::ROUTE`](super::stream::method::ROUTE). The PC
//! hands it to the router that answers over HTTPS, so routes, permissions and limits are the same.
//!
//! The request's JSON is [`RouteRequest`], the answer's is [`RouteAnswer`], the status is in the
//! answer's head. Each at most [`MAX_JSON`]. After it come as many raw bytes as its `bytes` says,
//! exactly the body HTTPS has. They end the stream.
//!
//! ```text
//! {"verb":"PUT","target":"/api/…?query","type":"application/json","bytes":96,"headers":{"if-match":"\"3\""}}
//! {"type":"application/json","bytes":812,"headers":{"etag":"\"7f3a\""}}
//! ```
//!
//! `type` is the content type and is absent without one. Of other headers only [`REQUEST_HEADERS`]
//! and [`HEADERS`] go along, and the key is absent from a request without any. A reader skips keys
//! and headers it doesn't know, and refuses one it knows twice. The target is the complete
//! HTTPS path and query, including `/api/native/v1` for the native API.
//!
//! On REQUEST, Range is refused ([`close::RANGE`]) and the clip content path gets
//! [`close::USE_FILE`]. On [FILE](super::stream::FILE), the paired router receives
//! the original Range header and returns its status and Content-Range. The final
//! answer may omit the length or set it to null. Only FIN ends the body.

use super::stream::close;
use crate::clipboard_sync::offers::{Parser, json_escape};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The JSON of a route's request or answer.
pub const MAX_JSON: u32 = 8 << 10;
/// Raw bytes after it. Routes have limits of their own below this.
pub const MAX_BYTES: u64 = 32 << 20;
pub const MAX_VERB: usize = 16;
pub const MAX_TARGET: usize = 2 << 10;
/// A percent-encoded folder path may fill the entire HTTP URI. Keep
/// ordinary requests and all answers at their existing smaller limits.
pub const MAX_FILE_TARGET: usize = u16::MAX as usize - 1;
pub const MAX_FILE_JSON: u32 = (MAX_FILE_TARGET as u32) + MAX_JSON;
const fn request_limit(file: bool) -> u32 {
    if file { MAX_FILE_JSON } else { MAX_JSON }
}
/// A content type or a header's value.
pub const MAX_VALUE: usize = 1 << 10;

/// The request's headers that go along, named as here: the conditions an answer may depend on.
pub const REQUEST_HEADERS: [&str; 2] = ["if-match", "if-none-match"];
/// Only on FILE. Refuse unrecognized conditions before a handler sees the request.
pub const FILE_HEADERS: [&str; 4] = [
    "if-match",
    "if-none-match",
    "range",
    "x-file-transfer-error",
];
/// The answer's.
pub const HEADERS: [&str; 7] = [
    "accept-ranges",
    "etag",
    "cache-control",
    "content-disposition",
    "retry-after",
    "content-range",
    "x-hub-current-revision",
];

/// Names of [`REQUEST_HEADERS`] or [`HEADERS`], each once at most, and their values.
pub type Headers = Vec<(&'static str, String)>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteRequest {
    /// Upper case. What a route doesn't have it refuses, as over HTTPS.
    pub verb: String,
    /// Path and query, percent-encoded: begins with one `/`, so it never names a scheme or host.
    pub target: String,
    pub kind: Option<String>,
    pub bytes: u64,
    pub headers: Headers,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteAnswer {
    pub kind: Option<String>,
    pub bytes: u64,
    pub headers: Headers,
}

/// Printable ASCII, as a header's value has to be.
fn value_ok(value: &str) -> bool {
    value.len() <= MAX_VALUE && value.bytes().all(|b| matches!(b, b' '..=b'~'))
}

fn target_ok(target: &str, file: bool) -> bool {
    target.len() <= (if file { MAX_FILE_TARGET } else { MAX_TARGET })
        && target.starts_with('/')
        && !target.starts_with("//")
        && target
            .bytes()
            .all(|b| matches!(b, b'!'..=b'~') && !matches!(b, b'#' | b'\\'))
}

/// Reads an object whose values `take` takes by their key.
fn object<'a>(
    json: &mut Parser<'a>,
    mut take: impl FnMut(&str, &mut Parser<'a>) -> Option<()>,
) -> Option<()> {
    json.expect_char('{')?;
    let mut first = true;
    loop {
        json.skip_ws();
        if json.peek() == Some('}') {
            return json.expect_char('}');
        }
        if !first {
            json.expect_char(',')?;
        }
        first = false;
        let key = json.parse_string()?;
        json.expect_char(':')?;
        take(&key, json)?;
    }
}

/// [`object`] with nothing around it.
fn whole<'a>(json: &'a [u8], take: impl FnMut(&str, &mut Parser<'a>) -> Option<()>) -> Option<()> {
    whole_with_limit(json, MAX_JSON, take)
}
fn whole_with_limit<'a>(
    json: &'a [u8],
    limit: u32,
    take: impl FnMut(&str, &mut Parser<'a>) -> Option<()>,
) -> Option<()> {
    if json.len() > limit as usize {
        return None;
    }
    let mut json = Parser::new(str::from_utf8(json).ok()?);
    object(&mut json, take)?;
    json.skip_ws();
    json.peek().is_none().then_some(())
}

/// Puts `value` into an empty `slot`.
fn once<T>(slot: &mut Option<T>, value: Option<T>) -> Option<()> {
    match slot.replace(value?) {
        None => Some(()),
        Some(_) => None,
    }
}

fn kind_json(kind: Option<&String>) -> String {
    kind.map_or_else(String::new, |kind| {
        format!("\"type\":\"{}\",", json_escape(kind))
    })
}

fn headers_ok(headers: &Headers, known: &[&str]) -> bool {
    headers.iter().enumerate().all(|(i, (name, value))| {
        let before = &headers[..i];
        known.contains(name) && value_ok(value) && before.iter().all(|(n, _)| n != name)
    })
}

fn headers_json(headers: &Headers) -> String {
    let header = |(name, value): &(_, String)| format!("\"{name}\":\"{}\"", json_escape(value));
    let headers: Vec<String> = headers.iter().map(header).collect();
    format!("\"headers\":{{{}}}", headers.join(","))
}

fn read_headers(
    json: &mut Parser<'_>,
    known: &[&'static str],
    mut range: Option<&mut bool>,
    strict: bool,
) -> Option<Headers> {
    let mut all = Vec::new();
    object(json, |key, json| {
        match known.iter().find(|name| **name == key) {
            Some(name) => all.push((*name, json.parse_string()?)),
            None => {
                if strict {
                    return None;
                }
                if key.eq_ignore_ascii_case("range")
                    && let Some(found) = &mut range
                {
                    **found = true;
                }
                json.skip_value()?;
            }
        }
        Some(())
    })?;
    Some(all)
}

fn bounded(json: String) -> Option<String> {
    (json.len() <= MAX_JSON as usize).then_some(json)
}

/// FETCH names one current offer on this attachment. Unknown kinds can be
/// decoded so both sides can refuse them explicitly.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fetch {
    pub kind: u16,
    pub revision: u64,
}
impl Fetch {
    pub fn encode(self) -> Vec<u8> {
        format!(r#"{{"kind":{},"revision":{}}}"#, self.kind, self.revision).into_bytes()
    }
    pub fn decode(data: &[u8]) -> Option<Self> {
        let (mut kind, mut revision) = (None, None);
        whole(data, |key, json| match key {
            "kind" => once(&mut kind, json.parse_u64()?.try_into().ok()),
            "revision" => once(&mut revision, json.parse_u64()),
            _ => None,
        })?;
        Some(Self {
            kind: kind?,
            revision: revision?,
        })
    }
}

impl RouteRequest {
    fn check(&self, range: bool, file: bool) -> Result<(), u32> {
        let path = self.target.split('?').next().unwrap_or_default();
        if !file
            && path
                .strip_prefix("/api/native/v1/dvr/clips/")
                .and_then(|path| path.strip_suffix("/content"))
                .is_some_and(|id| !id.is_empty() && !id.contains('/'))
        {
            return Err(close::USE_FILE);
        }
        if !file
            && (range
                || self
                    .headers
                    .iter()
                    .any(|(key, _)| key.eq_ignore_ascii_case("range")))
        {
            return Err(close::RANGE);
        }
        ((1..=MAX_VERB).contains(&self.verb.len())
            && self.verb.bytes().all(|b| b.is_ascii_uppercase())
            && target_ok(&self.target, file)
            && self.kind.as_deref().is_none_or(value_ok)
            && (file || self.bytes <= MAX_BYTES)
            && headers_ok(
                &self.headers,
                if file {
                    &FILE_HEADERS
                } else {
                    &REQUEST_HEADERS
                },
            ))
        .then_some(())
        .ok_or(close::FORMAT)
    }

    /// Returns the same stream close code as [`Self::decode`] on refusal.
    pub fn encode(&self) -> Result<String, u32> {
        self.encode_for(false)
    }

    /// The FILE stream carries a streaming ROUTE, including range conditions.
    pub fn encode_file(&self) -> Result<String, u32> {
        self.encode_for(true)
    }

    fn encode_for(&self, file: bool) -> Result<String, u32> {
        self.check(false, file)?;
        let headers = match self.headers.is_empty() {
            true => String::new(),
            false => format!(",{}", headers_json(&self.headers)),
        };
        let json = format!(
            "{{\"verb\":\"{}\",\"target\":\"{}\",{}\"bytes\":{}{headers}}}",
            self.verb,
            json_escape(&self.target),
            kind_json(self.kind.as_ref()),
            self.bytes
        );
        (json.len() <= request_limit(file) as usize)
            .then_some(json)
            .ok_or(close::LIMIT)
    }

    /// Reads the request or gives the stream close code for the caller to send.
    pub fn decode(json: &[u8]) -> Result<Self, u32> {
        Self::decode_for(json, false)
    }

    pub fn decode_file(json: &[u8]) -> Result<Self, u32> {
        Self::decode_for(json, true)
    }

    fn decode_for(json: &[u8], file: bool) -> Result<Self, u32> {
        let mut range = false;
        let (mut verb, mut target, mut kind, mut bytes) = (None, None, None, None);
        let mut headers = None;
        whole_with_limit(json, request_limit(file), |key, json| match key {
            "verb" => once(&mut verb, json.parse_string()),
            "target" => once(&mut target, json.parse_string()),
            "type" => once(&mut kind, json.parse_string()),
            "bytes" => once(&mut bytes, json.parse_u64()),
            "headers" => once(
                &mut headers,
                read_headers(
                    json,
                    if file {
                        &FILE_HEADERS
                    } else {
                        &REQUEST_HEADERS
                    },
                    Some(&mut range),
                    file,
                ),
            ),
            _ => json.skip_value(),
        })
        .ok_or(close::FORMAT)?;
        let request = Self {
            verb: verb.ok_or(close::FORMAT)?,
            target: target.ok_or(close::FORMAT)?,
            kind,
            bytes: bytes.ok_or(close::FORMAT)?,
            headers: headers.unwrap_or_default(),
        };
        request.check(range, file)?;
        Ok(request)
    }
}

/// FILE may omit the length for a producer that cannot know it in advance.
/// Even for a declared length, only a clean FIN completes the body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileAnswer {
    pub kind: Option<String>,
    pub bytes: Option<u64>,
    pub headers: Headers,
}

impl FileAnswer {
    pub fn encode(&self) -> Option<String> {
        if !self.kind.as_deref().is_none_or(value_ok) || !headers_ok(&self.headers, &HEADERS) {
            return None;
        }
        let length = self
            .bytes
            .map_or_else(String::new, |n| format!("\"bytes\":{n},"));
        bounded(format!(
            "{{{}{length}{}}}",
            kind_json(self.kind.as_ref()),
            headers_json(&self.headers)
        ))
    }

    pub fn decode(json: &[u8]) -> Option<Self> {
        let (mut kind, mut bytes, mut headers) = (None, None, None);
        whole(json, |key, json| match key {
            "type" => once(&mut kind, json.parse_string()),
            "bytes" => {
                json.skip_ws();
                let length = if json.peek() == Some('n') {
                    json.skip_value()?;
                    None
                } else {
                    Some(json.parse_u64()?)
                };
                once(&mut bytes, Some(length))
            }
            "headers" => once(&mut headers, read_headers(json, &HEADERS, None, false)),
            _ => json.skip_value(),
        })?;
        let headers = headers.unwrap_or_default();
        (kind.as_deref().is_none_or(value_ok) && headers_ok(&headers, &HEADERS)).then_some(Self {
            kind,
            bytes: bytes.flatten(),
            headers,
        })
    }
}

impl RouteAnswer {
    pub fn encode(&self) -> Option<String> {
        if self.bytes > MAX_BYTES {
            return None;
        }
        FileAnswer {
            kind: self.kind.clone(),
            bytes: Some(self.bytes),
            headers: self.headers.clone(),
        }
        .encode()
    }

    pub fn decode(json: &[u8]) -> Option<Self> {
        let file = FileAnswer::decode(json)?;
        Some(Self {
            kind: file.kind,
            bytes: file.bytes.filter(|n| *n <= MAX_BYTES)?,
            headers: file.headers,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_handles_long_percent_encoded_names_without_expanding_requests() {
        let mut req = RouteRequest {
            verb: "GET".into(),
            target: format!(
                "/api/native/v1/folders/key/content?path={}",
                "%E8%89%B2".repeat(230)
            ),
            ..Default::default()
        };
        assert!(req.encode().is_err());
        for len in [req.target.len(), MAX_FILE_TARGET] {
            req.target.push_str(&"x".repeat(len - req.target.len()));
            let json = req.encode_file().unwrap();
            assert!(RouteRequest::decode_file(json.as_bytes()).is_ok_and(|r| r == req));
        }
        req.target.push('x');
        assert!(req.encode_file().is_err());
    }

    use super::*;
    use alloc::borrow::ToOwned;

    #[test]
    fn file_heads_do_not_extend_the_small_route_or_drop_conditions() {
        for (length, vector) in [
            (None, &br#"{"headers":{}}"#[..]),
            (Some(0), &br#"{"bytes":0,"headers":{}}"#[..]),
            (
                Some(2147483648),
                &br#"{"bytes":2147483648,"headers":{}}"#[..],
            ),
        ] {
            let reply = FileAnswer {
                bytes: length,
                ..Default::default()
            };
            assert_eq!(reply.encode().unwrap().as_bytes(), vector);
            assert_eq!(FileAnswer::decode(vector), Some(reply));
            assert_eq!(RouteAnswer::decode(vector).is_some(), length == Some(0));
        }
        let unknown = br#"{"bytes":null,"headers":{}}"#;
        assert_eq!(FileAnswer::decode(unknown), Some(FileAnswer::default()));
        assert!(RouteAnswer::decode(unknown).is_none());
        assert!(FileAnswer::decode(br#"{"bytes":null,"bytes":0}"#).is_none());
        let range = br#"{"verb":"GET","target":"/api/v1/file-transfer/a/1","bytes":0,"headers":{"range":"bytes=1-9"}}"#;
        assert_eq!(
            RouteRequest::decode_file(range)
                .unwrap()
                .encode_file()
                .unwrap()
                .as_bytes(),
            range
        );
        assert_eq!(RouteRequest::decode(range), Err(close::RANGE));
        for json in [
            &br#"{"verb":"POST","target":"/a","bytes":1,"headers":{"cookie":"x"}}"#[..],
            &br#"{"verb":"GET","target":"/a","bytes":0,"headers":{"range":"a","range":"b"}}"#[..],
        ] {
            assert!(RouteRequest::decode_file(json).is_err());
        }
    }

    fn target(target: &str) -> Option<RouteRequest> {
        RouteRequest::decode(
            format!("{{\"verb\":\"GET\",\"target\":\"{target}\",\"bytes\":0}}").as_bytes(),
        )
        .ok()
    }

    #[test]
    fn a_target_stays_on_this_pc() {
        for good in [
            "/",
            "/api/native/v1/library?all=1&q=%C3%A4",
            "/api//x",
            "/a:b@c",
        ] {
            assert_eq!(target(good).unwrap().target, good);
        }
        for bad in [
            "",
            "api",
            "//elsewhere/api",
            "/\\\\elsewhere",
            "https://elsewhere/api",
            "*",
            "/a b",
            "/a\\r\\nx: y",
            "/a\\u0000",
            "/a\\u007f",
            "/ä",
            "/a#b",
        ] {
            assert_eq!(target(bad), None, "{bad}");
        }
        assert!(target(&format!("/{}", "a".repeat(MAX_TARGET - 1))).is_some());
        assert!(target(&format!("/{}", "a".repeat(MAX_TARGET))).is_none());
    }

    #[test]
    fn requests_are_read_with_room_to_grow() {
        let read = |json: &str| RouteRequest::decode(json.as_bytes()).ok();
        let wanted = RouteRequest {
            verb: "PUT".to_owned(),
            target: "/a".to_owned(),
            bytes: MAX_BYTES,
            ..Default::default()
        };
        let json = "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":33554432}";
        assert_eq!(wanted.encode().as_deref(), Ok(json));
        for same in [
            json,
            " { \"bytes\" : 33554432 , \"new\":[{\"a\":null}], \"target\":\"\\/a\",\"verb\":\"P\\u0055T\" } ",
        ] {
            assert_eq!(read(same).as_ref(), Some(&wanted), "{same}");
        }
        for bad in [
            "",
            "{}",
            "[]",
            "{\"verb\":\"PUT\",\"target\":\"/a\"}",
            "{\"verb\":\"PUT\",\"bytes\":0}",
            "{\"target\":\"/a\",\"bytes\":0}",
            "{\"verb\":\"put\",\"target\":\"/a\",\"bytes\":0}",
            "{\"verb\":\"\",\"target\":\"/a\",\"bytes\":0}",
            "{\"verb\":\"PUTPUTPUTPUTPUTPU\",\"target\":\"/a\",\"bytes\":0}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":33554433}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":-1}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":1.5}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":18446744073709551616}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"type\":\"a\\nb\",\"bytes\":0}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"type\":null,\"bytes\":0}",
            // Two readers could take different ones.
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"target\":\"/b\",\"bytes\":0}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":0}x",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":0,\"headers\":{\"if-match\":3}}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":0,\"headers\":{\"if-match\":\"1\",\"if-match\":\"2\"}}",
            "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":0,\"headers\":{\"if-match\":\"1\\r\\nx: y\"}}",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        let long = format!("{json}{}", " ".repeat(MAX_JSON as usize - json.len()));
        assert_eq!(read(&long), Some(wanted));
        assert_eq!(read(&format!("{long} ")), None);
        // Of headers the conditions alone.
        let json = "{\"verb\":\"PUT\",\"target\":\"/a\",\"bytes\":0,\"headers\":{\"cookie\":\"a\",\"if-match\":\"\\\"0\\\"\",\"etag\":\"b\"}}";
        let headers = Vec::from([("if-match", "\"0\"".to_owned())]);
        assert_eq!(read(json).unwrap().headers, headers);
        for bad in [
            ("etag", "\"0\"".to_owned()),
            ("if-match", "a".repeat(MAX_VALUE + 1)),
        ] {
            let request = RouteRequest {
                verb: "PUT".to_owned(),
                target: "/a".to_owned(),
                headers: Vec::from([bad]),
                ..Default::default()
            };
            assert_eq!(request.encode(), Err(close::FORMAT));
        }
    }

    #[test]
    fn answers_carry_the_listed_headers_alone() {
        let read = |json: &str| RouteAnswer::decode(json.as_bytes());
        let answer = |headers: Vec<(&'static str, String)>| RouteAnswer {
            kind: None,
            bytes: 0,
            headers,
        };
        assert_eq!(read("{\"bytes\":0}"), Some(answer(Vec::new())));
        assert_eq!(
            read(
                "{\"bytes\":0,\"headers\":{\"set-cookie\":\"a\",\"etag\":\"\\\"1\\\"\",\"x\":{}}}"
            ),
            Some(answer(Vec::from([("etag", "\"1\"".to_owned())])))
        );
        for bad in [
            "{\"headers\":{}}",
            "{\"bytes\":0,\"headers\":[]}",
            "{\"bytes\":0,\"headers\":{\"etag\":1}}",
            "{\"bytes\":0,\"headers\":{\"etag\":\"a\\r\\nb\"}}",
            "{\"bytes\":0,\"headers\":{\"etag\":\"a\",\"etag\":\"b\"}}",
            "{\"bytes\":0,\"headers\":{},\"headers\":{}}",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        for bad in [
            Vec::from([("set-cookie", String::new())]),
            Vec::from([("etag", String::new()), ("etag", String::new())]),
            Vec::from([("etag", "ä".to_owned())]),
            Vec::from([("etag", "a".repeat(MAX_VALUE + 1))]),
            // Each is allowed, and together with what JSON adds they are too long.
            HEADERS.map(|name| (name, "\"".repeat(MAX_VALUE))).to_vec(),
        ] {
            assert_eq!(answer(bad).encode(), None);
        }
    }
}
