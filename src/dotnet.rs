//! Managed (.NET / Mono) frame resolution with Portable PDBs.
//!
//! A Mono release build cannot put file and line into its stack traces, so the Sentry .NET SDK
//! sends, per frame, the method's metadata token (`function_id`), the IL offset
//! (`instruction_addr`) and `addr_mode: "rel:N"` pointing at `debug_meta.images[N]`, a `pe_dotnet`
//! image whose `debug_id` names the Portable PDB. The PDB's sequence points map
//! (method row, IL offset) to a source line.
//!
//! Lookup as in Symbolicator (`crates/symbolicator-native/src/symbolication/dotnet.rs`): the token's
//! value is passed to `PortablePdbCache::lookup` as is; the cache uses the MethodDef row.

use symbolic::common::DebugId;
use symbolic::ppdb::{PortablePdb, PortablePdbCache, PortablePdbCacheConverter};

#[derive(Debug, thiserror::Error)]
pub enum PpdbError {
    #[error("not a portable PDB: {0}")]
    Format(#[from] symbolic::ppdb::FormatError),
    #[error("cannot build line cache: {0}")]
    Cache(#[from] symbolic::ppdb::CacheError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// A Portable PDB turned into a compact, owned line table.
pub struct PpdbLines {
    cache_bytes: Vec<u8>,
    pub debug_id: DebugId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLine {
    pub abs_path: String,
    pub filename: String,
    pub lineno: u32,
}

impl PpdbLines {
    pub fn from_pdb(bytes: &[u8]) -> Result<Self, PpdbError> {
        let pdb = PortablePdb::parse(bytes)?;
        let mut converter = PortablePdbCacheConverter::new();
        converter.process_portable_pdb(&pdb)?;
        let mut cache_bytes = Vec::new();
        converter.serialize(&mut cache_bytes)?;
        let debug_id = PortablePdbCache::parse(&cache_bytes)?.debug_id();
        Ok(PpdbLines {
            cache_bytes,
            debug_id,
        })
    }

    /// Resolves a frame: `function_id` is the method token, `il_offset` the IL offset.
    pub fn lookup(&self, function_id: u32, il_offset: u32) -> Option<ResolvedLine> {
        let cache = PortablePdbCache::parse(&self.cache_bytes).ok()?;
        let info = cache.lookup(function_id, il_offset)?;
        let abs_path = info.file_name.to_string();
        let filename = symbolic::common::split_path(&abs_path).1.to_string();
        Some(ResolvedLine {
            abs_path,
            filename,
            lineno: info.line,
        })
    }
}

/// Parses `0x1b` / `27` as sent in `instruction_addr` and `function_id`.
pub fn parse_hex_or_dec(s: &str) -> Option<u64> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

/// `rel:3` → 3.
pub fn parse_addr_mode(s: &str) -> Option<usize> {
    s.strip_prefix("rel:")?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbers() {
        assert_eq!(parse_hex_or_dec("0x1b"), Some(27));
        assert_eq!(parse_hex_or_dec("27"), Some(27));
        assert_eq!(parse_hex_or_dec("zz"), None);
        assert_eq!(parse_addr_mode("rel:2"), Some(2));
        assert_eq!(parse_addr_mode("abs"), None);
    }
}
