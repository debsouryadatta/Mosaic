//! HTTP byte ranges, and streaming a local file opened read-only.

use std::path::Path;
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::http::{header, HeaderMap, Response, StatusCode};
use futures_util::StreamExt;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio_util::io::ReaderStream;

const CHUNK: usize = 256 * 1024;
pub const SVG_MIME: &str = "image/svg+xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    /// No usable range: send everything with `200`.
    Full,
    /// Inclusive bounds, sent with `206`.
    Partial { start: u64, end: u64 },
    /// `416`
    Unsatisfiable,
}

/// Parses a `Range` header. Malformed and multi-range headers are ignored, as RFC 9110 allows.
pub fn parse_range(header: Option<&str>, total: u64) -> ByteRange {
    let parsed = header
        .and_then(|h| h.trim().split_once('='))
        .filter(|(unit, spec)| unit.trim().eq_ignore_ascii_case("bytes") && !spec.contains(','))
        .and_then(|(_, spec)| spec.split_once('-'))
        .map(|(first, last)| (first.trim(), last.trim()));
    let Some((first, last)) = parsed else { return ByteRange::Full };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !digits(first) || !digits(last) || (first.is_empty() && last.is_empty()) {
        return ByteRange::Full;
    }
    // Only overflow can fail here, and a number that large is past the end of any file.
    let number = |s: &str| s.parse::<u64>().unwrap_or(u64::MAX);
    if first.is_empty() {
        let suffix = number(last);
        if suffix == 0 || total == 0 {
            return ByteRange::Unsatisfiable;
        }
        return ByteRange::Partial { start: total.saturating_sub(suffix), end: total - 1 };
    }
    let start = number(first);
    if !last.is_empty() && number(last) < start {
        return ByteRange::Full;
    }
    if start >= total {
        return ByteRange::Unsatisfiable;
    }
    let end = if last.is_empty() { total - 1 } else { number(last).min(total - 1) };
    ByteRange::Partial { start, end }
}

/// What a client asked for, independent of where the bytes come from.
#[derive(Debug, Clone, Default)]
pub struct StreamRequest {
    pub range: Option<String>,
    pub if_range: Option<String>,
    pub head: bool,
}

impl StreamRequest {
    pub fn new(headers: &HeaderMap, head: bool) -> Self {
        let get = |name| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        Self { range: get(header::RANGE), if_range: get(header::IF_RANGE), head }
    }

    pub fn resolve(&self, total: u64, etag: &str) -> ByteRange {
        if self.if_range.as_deref().is_some_and(|tag| tag != etag) {
            return ByteRange::Full;
        }
        parse_range(self.range.as_deref(), total)
    }
}

/// Status and headers for a media response. `body` is dropped for `416`.
pub fn media_response(range: ByteRange, total: u64, mime: &str, etag: &str, body: Body) -> Response<Body> {
    let mut builder = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, mime)
        .header(header::ETAG, etag)
        // Keeps WebKit from writing clips into its own disk cache.
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if mime == SVG_MIME {
        // Opened as a page, an SVG could run scripts that read the token from its own URL.
        builder = builder.header(header::CONTENT_SECURITY_POLICY, "sandbox");
    }
    let response = match range {
        ByteRange::Full => builder.header(header::CONTENT_LENGTH, total).body(body),
        ByteRange::Partial { start, end } => builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_LENGTH, end - start + 1)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
            .body(body),
        ByteRange::Unsatisfiable => builder
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_LENGTH, 0)
            .header(header::CONTENT_RANGE, format!("bytes */{total}"))
            .body(Body::empty()),
    };
    response.expect("media response headers are always valid")
}

/// Streams a regular file. `guard` is held until the body has been sent or dropped.
pub async fn file_response<G: Send + 'static>(
    path: &Path,
    mime: &str,
    request: &StreamRequest,
    guard: G,
) -> std::io::Result<Response<Body>> {
    let mut file = tokio::fs::File::open(path).await?;
    let meta = file.metadata().await?;
    if !meta.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "not a file"));
    }
    let total = meta.len();
    let stamp = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    let etag = format!("\"{total:x}-{:x}\"", stamp.unwrap_or_default().as_millis());
    let range = request.resolve(total, &etag);
    let (start, length) = match range {
        ByteRange::Full => (0, total),
        ByteRange::Partial { start, end } => (start, end - start + 1),
        ByteRange::Unsatisfiable => (0, 0),
    };
    let body = if request.head || length == 0 {
        Body::empty()
    } else {
        file.seek(SeekFrom::Start(start)).await?;
        let stream = ReaderStream::with_capacity(file.take(length), CHUNK);
        Body::from_stream(stream.inspect(move |_| {
            let _held = &guard;
        }))
    };
    Ok(media_response(range, total, mime, &etag, body))
}

#[cfg(test)]
mod tests {
    use super::ByteRange::{Full, Partial, Unsatisfiable};
    use super::*;

    #[test]
    fn parses_ranges() {
        let cases = [
            (None, Full),
            (Some("bytes=0-0"), Partial { start: 0, end: 0 }),
            (Some("bytes=0-1"), Partial { start: 0, end: 1 }),
            (Some("bytes=10-"), Partial { start: 10, end: 99 }),
            (Some("bytes=10-5000"), Partial { start: 10, end: 99 }),
            (Some("bytes=-20"), Partial { start: 80, end: 99 }),
            (Some("bytes=-500"), Partial { start: 0, end: 99 }),
            (Some("Bytes = 1 - 2"), Partial { start: 1, end: 2 }),
            (Some("bytes=100-"), Unsatisfiable),
            (Some("bytes=99999999999999999999999-"), Unsatisfiable),
            (Some("bytes=-0"), Unsatisfiable),
            (Some("bytes=20-10"), Full),
            (Some("bytes=0-1,5-6"), Full),
            (Some("bytes=-"), Full),
            (Some("bytes=+1-2"), Full),
            (Some("items=0-1"), Full),
            (Some("nonsense"), Full),
        ];
        for (header, expected) in cases {
            assert_eq!(parse_range(header, 100), expected, "{header:?}");
        }
        assert_eq!(parse_range(Some("bytes=0-"), 0), Unsatisfiable);
    }

    #[test]
    fn stale_if_range_sends_the_whole_file() {
        let request =
            StreamRequest { range: Some("bytes=0-1".into()), if_range: Some("\"old\"".into()), head: false };
        assert_eq!(request.resolve(10, "\"new\""), Full);
        assert_eq!(request.resolve(10, "\"old\""), Partial { start: 0, end: 1 });
    }
}
