//! Request body decoding: `Content-Encoding` gzip, deflate, zstd and br, like Relay's
//! `relay-server/src/middlewares/decompression.rs`. Each step is bounded by `limit` so a small
//! compressed body cannot expand without end.

use std::io::Read;

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("unsupported content encoding {0:?}")]
    Unsupported(String),
    #[error("body is larger than {0} bytes after decoding")]
    TooLarge(usize),
    #[error("cannot decode body: {0}")]
    Io(#[from] std::io::Error),
}

/// Decodes `body` according to a `Content-Encoding` header value (encodings applied in order, so
/// they are undone in reverse).
pub fn decode_body(encoding: Option<&str>, body: Vec<u8>, limit: usize) -> Result<Vec<u8>, DecodeError> {
    let Some(encoding) = encoding else {
        return Ok(body);
    };
    let mut data = body;
    for enc in encoding.split(',').rev() {
        let enc = enc.trim().to_ascii_lowercase();
        data = match enc.as_str() {
            "" | "identity" => data,
            "gzip" | "x-gzip" => read_limited(flate2::read::MultiGzDecoder::new(&data[..]), limit)?,
            "deflate" => {
                // HTTP "deflate" is zlib-wrapped, but some clients send raw deflate.
                match read_limited(flate2::read::ZlibDecoder::new(&data[..]), limit) {
                    Ok(d) => d,
                    Err(DecodeError::Io(_)) => {
                        read_limited(flate2::read::DeflateDecoder::new(&data[..]), limit)?
                    }
                    Err(e) => return Err(e),
                }
            }
            "zstd" => read_limited(zstd::stream::read::Decoder::new(&data[..])?, limit)?,
            "br" => read_limited(brotli::Decompressor::new(&data[..], 4096), limit)?,
            other => return Err(DecodeError::Unsupported(other.to_string())),
        };
    }
    Ok(data)
}

fn read_limited(r: impl Read, limit: usize) -> Result<Vec<u8>, DecodeError> {
    let mut out = Vec::new();
    r.take(limit as u64 + 1).read_to_end(&mut out)?;
    if out.len() > limit {
        return Err(DecodeError::TooLarge(limit));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const TEXT: &[u8] = b"{\"event_id\":\"9ec79c33ec9942ab8353589fcb2e04dc\"}\n";

    #[test]
    fn identity() {
        assert_eq!(decode_body(None, TEXT.to_vec(), 1000).unwrap(), TEXT);
        assert_eq!(decode_body(Some("identity"), TEXT.to_vec(), 1000).unwrap(), TEXT);
    }

    #[test]
    fn gzip() {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(TEXT).unwrap();
        let z = e.finish().unwrap();
        assert_eq!(decode_body(Some("gzip"), z, 1000).unwrap(), TEXT);
    }

    #[test]
    fn deflate_zlib_and_raw() {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(TEXT).unwrap();
        assert_eq!(decode_body(Some("deflate"), e.finish().unwrap(), 1000).unwrap(), TEXT);
        let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(TEXT).unwrap();
        assert_eq!(decode_body(Some("deflate"), e.finish().unwrap(), 1000).unwrap(), TEXT);
    }

    #[test]
    fn zstd_and_br() {
        let z = zstd::encode_all(TEXT, 3).unwrap();
        assert_eq!(decode_body(Some("zstd"), z, 1000).unwrap(), TEXT);
        let mut b = Vec::new();
        brotli::CompressorWriter::new(&mut b, 4096, 5, 22).write_all(TEXT).unwrap();
        assert_eq!(decode_body(Some("br"), b, 1000).unwrap(), TEXT);
    }

    #[test]
    fn limit_and_unknown() {
        let z = zstd::encode_all(&[0u8; 10_000][..], 3).unwrap();
        assert!(matches!(decode_body(Some("zstd"), z, 100), Err(DecodeError::TooLarge(100))));
        assert!(matches!(decode_body(Some("lzma"), vec![], 100), Err(DecodeError::Unsupported(_))));
    }
}
