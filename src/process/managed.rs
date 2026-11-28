//! Managed frame symbolication for Mono/.NET events: method token + IL offset → file and line,
//! from Portable PDBs in the debug file store (see `crate::dotnet`).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use symbolic::common::DebugId;

use crate::difs::DifStore;
use crate::dotnet::{PpdbLines, parse_addr_mode, parse_hex_or_dec};
use crate::grouping::for_each_stacktrace_mut;

/// A small cache of parsed PDB line tables, keyed by debug id. Entries are compact (a few hundred
/// KB for a game's Assembly-CSharp), so a handful covers the active releases.
pub struct PpdbCache {
    inner: Mutex<(HashMap<String, Option<Arc<PpdbLines>>>, VecDeque<String>)>,
    capacity: usize,
}

impl PpdbCache {
    pub fn new(capacity: usize) -> Self {
        PpdbCache {
            inner: Mutex::new((HashMap::new(), VecDeque::new())),
            capacity,
        }
    }

    /// Loads the PDB for `debug_id` from the store; `None` when it is not there (yet).
    pub fn get(&self, store: &DifStore, debug_id: &DebugId) -> Option<Arc<PpdbLines>> {
        let key = debug_id.breakpad().to_string().to_lowercase();
        {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(Some(v)) = g.0.get(&key) {
                return Some(v.clone());
            }
        }
        let path = store.path_for_debug_id(debug_id, "debuginfo");
        let loaded = std::fs::read(&path).ok().and_then(|b| match PpdbLines::from_pdb(&b) {
            Ok(l) => Some(Arc::new(l)),
            Err(e) => {
                tracing::warn!("cannot read portable pdb {}: {e}", path.display());
                None
            }
        });
        // Only successful loads are cached: a missing PDB may be uploaded any moment.
        if let Some(l) = &loaded {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.1.len() >= self.capacity
                && let Some(old) = g.1.pop_front()
            {
                g.0.remove(&old);
            }
            g.0.insert(key.clone(), Some(l.clone()));
            g.1.push_back(key);
        }
        loaded
    }

    pub fn forget(&self, debug_id: &DebugId) {
        let key = debug_id.breakpad().to_string().to_lowercase();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.0.remove(&key);
        g.1.retain(|k| k != &key);
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ManagedResult {
    pub frames_resolved: usize,
    /// Debug ids of `pe_dotnet` images that frames point into but whose PDB is missing.
    pub missing: Vec<String>,
}

/// Resolves every managed frame of the event in place. Frames keep their raw values; resolved
/// ones get `filename`, `abs_path`, `lineno` and `data.symbolicated = true`.
pub fn symbolicate_managed(event: &mut Value, store: &DifStore, cache: &PpdbCache) -> ManagedResult {
    let images: Vec<Value> = event
        .pointer("/debug_meta/images")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if images.is_empty() {
        return ManagedResult::default();
    }
    let mut result = ManagedResult::default();
    let mut missing = std::collections::BTreeSet::new();
    for_each_stacktrace_mut(event, |st| {
        let Some(frames) = st.get_mut("frames").and_then(Value::as_array_mut) else {
            return;
        };
        for frame in frames {
            let Some(idx) = frame.get("addr_mode").and_then(Value::as_str).and_then(parse_addr_mode) else {
                continue;
            };
            let Some(image) = images.get(idx) else { continue };
            if image.get("type").and_then(Value::as_str) != Some("pe_dotnet") {
                continue;
            }
            let (Some(token), Some(il)) = (
                frame.get("function_id").and_then(Value::as_str).and_then(parse_hex_or_dec),
                frame.get("instruction_addr").and_then(Value::as_str).and_then(parse_hex_or_dec),
            ) else {
                continue;
            };
            let Some(debug_id) = image
                .get("debug_id")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<DebugId>().ok())
            else {
                continue;
            };
            let Some(lines) = cache.get(store, &debug_id) else {
                missing.insert(debug_id.to_string());
                continue;
            };
            if let Some(line) = lines.lookup(token as u32, il as u32) {
                let obj = frame.as_object_mut().expect("frame object");
                obj.insert("filename".into(), Value::String(line.filename));
                obj.insert("abs_path".into(), Value::String(line.abs_path.clone()));
                obj.insert("lineno".into(), Value::from(line.lineno));
                if let Some((pre, ctx, post)) = lines.source(&line.abs_path).and_then(|src| crate::dotnet::context_lines(src, line.lineno, 5)) {
                    obj.insert("pre_context".into(), Value::from(pre));
                    obj.insert("context_line".into(), Value::from(ctx));
                    obj.insert("post_context".into(), Value::from(post));
                }
                let data = obj.entry("data").or_insert_with(|| Value::Object(Default::default()));
                if let Some(d) = data.as_object_mut() {
                    d.insert("symbolicated".into(), Value::Bool(true));
                }
                result.frames_resolved += 1;
            }
        }
    });
    result.missing = missing.into_iter().collect();
    result
}
