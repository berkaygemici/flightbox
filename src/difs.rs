//! Debug information file (DIF) store.
//!
//! Files are kept in Symbolicator's "unified" directory layout, so a Symbolicator container can
//! read the store directly as a `filesystem` source:
//! `<id[..2]>/<id[2..]>/{executable,debuginfo,breakpad,sourcebundle}`. PE/PDB/Portable PDB are
//! indexed by the lowercase breakpad debug id; Mach-O and ELF by code id (Mach-O falls back to the
//! UUID). Rules from Symbolicator: `crates/symbolicator-sources/src/paths.rs` (`get_unified_path`,
//! `get_search_target_id`) and `crates/symsorter/src/utils.rs`.

use std::path::{Path, PathBuf};

use symbolic::common::DebugId;
use symbolic::debuginfo::{Archive, FileFormat, Object, ObjectKind};

#[derive(Debug, thiserror::Error)]
pub enum DifError {
    #[error("not a debug file: {0}")]
    Parse(#[from] symbolic::debuginfo::ObjectError),
    #[error("debug file has no usable identifier")]
    NoId,
    #[error("unsupported debug file kind")]
    Unsupported,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// One object found in an uploaded file.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DifInfo {
    pub debug_id: String,
    pub code_id: Option<String>,
    pub object_name: Option<String>,
    pub arch: String,
    pub file_format: String,
    pub kind: String,
    /// Path relative to the store root.
    pub path: String,
    pub features: Vec<&'static str>,
}

pub fn unified_id(obj: &Object) -> Result<String, DifError> {
    let use_debug_id = matches!(
        obj.file_format(),
        FileFormat::Pe | FileFormat::Pdb | FileFormat::PortablePdb
    ) || obj.code_id().is_none();
    if use_debug_id {
        let id = obj.debug_id();
        if id.is_nil() {
            return Err(DifError::NoId);
        }
        if obj.file_format() == FileFormat::MachO {
            return Ok(id.uuid().as_simple().to_string());
        }
        return Ok(id.breakpad().to_string().to_lowercase());
    }
    Ok(obj.code_id().ok_or(DifError::NoId)?.as_str().to_string())
}

pub fn unified_suffix(obj: &Object) -> Result<&'static str, DifError> {
    Ok(match (obj.kind(), obj.file_format()) {
        (_, FileFormat::Breakpad) => "breakpad",
        (_, FileFormat::PortablePdb) => "debuginfo",
        (ObjectKind::Sources, FileFormat::SourceBundle) => "sourcebundle",
        (ObjectKind::Debug, _) => "debuginfo",
        (ObjectKind::Library | ObjectKind::Executable, _) => "executable",
        _ => return Err(DifError::Unsupported),
    })
}

fn features(obj: &Object) -> Vec<&'static str> {
    let mut f = Vec::new();
    if obj.has_symbols() {
        f.push("symtab");
    }
    if obj.has_debug_info() {
        f.push("debug");
    }
    if obj.has_unwind_info() {
        f.push("unwind");
    }
    if obj.has_sources() {
        f.push("sources");
    }
    f
}

pub struct DifStore {
    root: PathBuf,
}

impl DifStore {
    pub fn new(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(DifStore { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Lists the objects in `data` without storing anything.
    pub fn inspect(data: &[u8]) -> Result<Vec<DifInfo>, DifError> {
        let archive = Archive::parse(data)?;
        let mut out = Vec::new();
        for obj in archive.objects() {
            let obj = obj?;
            let (Ok(id), Ok(suffix)) = (unified_id(&obj), unified_suffix(&obj)) else {
                continue;
            };
            out.push(DifInfo {
                debug_id: obj.debug_id().to_string(),
                code_id: obj.code_id().map(|c| c.to_string()),
                object_name: None,
                arch: obj.arch().name().to_string(),
                file_format: obj.file_format().name().to_string(),
                kind: obj.kind().name().to_string(),
                path: format!("{}/{}/{}", &id[..2], &id[2..], suffix),
                features: features(&obj),
            });
        }
        Ok(out)
    }

    /// Stores every object of `data` (a fat Mach-O is stored once per architecture's id; the whole
    /// file is kept, Symbolicator picks the matching slice). Returns what was stored.
    pub fn store(&self, data: &[u8], name: Option<&str>) -> Result<Vec<DifInfo>, DifError> {
        let mut infos = Self::inspect(data)?;
        if infos.is_empty() {
            return Err(DifError::Unsupported);
        }
        for info in &mut infos {
            info.object_name = name.map(str::to_string);
            let target = self.root.join(&info.path);
            std::fs::create_dir_all(target.parent().expect("has parent"))?;
            let tmp = target.with_extension("tmp");
            std::fs::write(&tmp, data)?;
            std::fs::rename(&tmp, &target)?;
            if let Some(name) = name {
                // Symbolicator ignores extra files; this one names the object for humans and the API.
                let meta = serde_json::json!({ "name": name, "info": &*info });
                std::fs::write(target.with_extension("meta.json"), serde_json::to_vec(&meta).unwrap())?;
            }
        }
        Ok(infos)
    }

    /// Stores an IL2CPP line mapping (`sentry-cli debug-files upload --il2cpp-mapping`): JSON
    /// mapping generated C++ lines to C# lines, recognised as Sentry does by its first byte and
    /// filed under the debug id the upload names (src/sentry/models/debugfile.py). It goes where
    /// Symbolicator looks for it, `<id>/il2cpp` next to the object it belongs to; `ids` are those
    /// object ids in the unified layout (symbolicator-sources paths.rs, get_unified_path).
    pub fn store_il2cpp(&self, data: &[u8], debug_id: &str, name: Option<&str>, ids: &[String]) -> Result<Vec<DifInfo>, DifError> {
        if !data.starts_with(b"{") || serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(data).is_err() {
            return Err(DifError::Unsupported);
        }
        let mut infos = Vec::new();
        for id in ids {
            if id.len() < 3 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
                continue;
            }
            let path = format!("{}/{}/il2cpp", &id[..2], &id[2..]);
            let target = self.root.join(&path);
            std::fs::create_dir_all(target.parent().expect("has parent"))?;
            let tmp = target.with_extension("tmp");
            std::fs::write(&tmp, data)?;
            std::fs::rename(&tmp, &target)?;
            let info = DifInfo {
                debug_id: debug_id.to_string(),
                code_id: None,
                object_name: name.map(str::to_string),
                arch: "any".into(),
                file_format: "il2cpp".into(),
                kind: "il2cpp".into(),
                path,
                features: vec!["il2cpp"],
            };
            let meta = serde_json::json!({ "name": name, "info": &info });
            std::fs::write(target.with_extension("meta.json"), serde_json::to_vec(&meta).unwrap())?;
            infos.push(info);
        }
        if infos.is_empty() {
            return Err(DifError::NoId);
        }
        Ok(infos)
    }

    /// Whether a debug file for `debug_id` (as sent in an event's `debug_meta`) is present.
    pub fn has_debug_id(&self, debug_id: &DebugId, suffix: &str) -> bool {
        let id = debug_id.breakpad().to_string().to_lowercase();
        self.root.join(&id[..2]).join(&id[2..]).join(suffix).exists()
    }

    pub fn path_for_debug_id(&self, debug_id: &DebugId, suffix: &str) -> PathBuf {
        let id = debug_id.breakpad().to_string().to_lowercase();
        self.root.join(&id[..2]).join(&id[2..]).join(suffix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PDB: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/crashlab-mac/Assembly-CSharp.pdb");
    const DLL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/crashlab-mac/Assembly-CSharp.dll");

    #[test]
    fn portable_pdb_goes_under_its_debug_id() {
        let infos = DifStore::inspect(&std::fs::read(PDB).unwrap()).unwrap();
        assert_eq!(infos.len(), 1);
        let i = &infos[0];
        assert_eq!(i.file_format, "portablepdb");
        // debug_meta of the event from this build: 24e55f10-...; the path is the breakpad form.
        assert!(i.path.ends_with("/debuginfo"), "{}", i.path);
        let id: DebugId = i.debug_id.parse().unwrap();
        assert_eq!(i.path, format!("{}/{}/debuginfo", &id.breakpad().to_string().to_lowercase()[..2], &id.breakpad().to_string().to_lowercase()[2..]));
    }

    #[test]
    fn dotnet_dll_is_an_executable() {
        let infos = DifStore::inspect(&std::fs::read(DLL).unwrap()).unwrap();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].file_format, "pe");
        assert!(infos[0].path.ends_with("/executable"));
    }

    #[test]
    fn store_writes_unified_layout() {
        let dir = std::env::temp_dir().join(format!("flightbox-difs-{}", std::process::id()));
        let store = DifStore::new(&dir).unwrap();
        let infos = store.store(&std::fs::read(PDB).unwrap(), Some("Assembly-CSharp.pdb")).unwrap();
        let id: DebugId = infos[0].debug_id.parse().unwrap();
        assert!(store.has_debug_id(&id, "debuginfo"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_garbage() {
        assert!(DifStore::inspect(b"hello world").is_err() || DifStore::inspect(b"hello world").unwrap().is_empty());
    }
}
