//! Real data: envelopes sent by the Sentry Unity SDK 4.8.0 from a Mono macOS player (the crashlab
//! test project, Unity 6000.3.15f1), and the Portable PDB of that exact build. Each managed frame's
//! IL offset + method token must resolve to the line in the source that threw.

use bytes::Bytes;
use flightbox::dotnet::{PpdbLines, parse_addr_mode, parse_hex_or_dec};
use flightbox::envelope::Envelope;
use serde_json::Value;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/crashlab-mac");

fn event(name: &str) -> Value {
    let raw = std::fs::read(format!("{FIXTURES}/{name}")).unwrap();
    let env = Envelope::parse(Bytes::from(raw)).unwrap();
    let item = env.items.iter().find(|i| i.ty() == "event").unwrap();
    serde_json::from_slice(&item.payload).unwrap()
}

/// (file, line, function) for each frame of the first exception, innermost last.
fn resolve(ev: &Value, pdb: &PpdbLines) -> Vec<(String, u32, String)> {
    let images = ev["debug_meta"]["images"].as_array().unwrap();
    let frames = ev["exception"]["values"][0]["stacktrace"]["frames"].as_array().unwrap();
    frames
        .iter()
        .filter_map(|f| {
            let image = &images[parse_addr_mode(f["addr_mode"].as_str()?)?];
            if image["debug_id"].as_str()? != pdb.debug_id.to_string() {
                return None; // another assembly (UnityEngine, mscorlib): no PDB here
            }
            let token = parse_hex_or_dec(f["function_id"].as_str()?)? as u32;
            let il = parse_hex_or_dec(f["instruction_addr"].as_str()?)? as u32;
            let line = pdb.lookup(token, il)?;
            Some((line.filename, line.lineno, f["function"].as_str()?.to_string()))
        })
        .collect()
}

fn pdb() -> PpdbLines {
    PpdbLines::from_pdb(&std::fs::read(format!("{FIXTURES}/Assembly-CSharp.pdb")).unwrap()).unwrap()
}

#[test]
fn pdb_debug_id_matches_event_image() {
    let ev = event("exception.envelope");
    let image = ev["debug_meta"]["images"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["code_file"].as_str().unwrap().ends_with("Assembly-CSharp.dll"))
        .unwrap();
    assert_eq!(image["type"], "pe_dotnet");
    assert_eq!(image["debug_id"].as_str().unwrap(), pdb().debug_id.to_string());
}

#[test]
fn unhandled_exception_resolves_to_lines() {
    let got = resolve(&event("exception.envelope"), &pdb());
    let want = vec![
        ("CrashLab.cs".to_string(), 59, "Update".to_string()),
        ("Inventory.cs".to_string(), 12, "OpenSlot".to_string()),
        ("Inventory.cs".to_string(), 19, "CountItems".to_string()),
    ];
    assert_eq!(got, want);
}

#[test]
fn null_reference_resolves_to_lines() {
    let got = resolve(&event("nullref.envelope"), &pdb());
    // Mono's JIT inlined `Measure` (Inventory.cs:42) into `NullRef`, so the SDK sent two frames;
    // the innermost one points at the call site, as it does in cloud Sentry.
    let want = vec![
        ("CrashLab.cs".to_string(), 61, "Update".to_string()),
        ("Inventory.cs".to_string(), 37, "NullRef".to_string()),
    ];
    assert_eq!(got, want);
}

#[test]
fn caught_exception_resolves_in_app_frames() {
    let got = resolve(&event("caught.envelope"), &pdb());
    // Frames inside mscorlib (File.ReadAllText ...) have no PDB here and are skipped.
    let want = vec![
        ("CrashLab.cs".to_string(), 74, "Run".to_string()),
        ("Inventory.cs".to_string(), 26, "Load".to_string()),
        ("Inventory.cs".to_string(), 31, "ReadSave".to_string()),
    ];
    assert_eq!(got, want);
}

#[test]
fn abs_path_is_the_mapped_source_root() {
    let line = pdb().lookup(0x0e, 0x3).unwrap();
    assert_eq!(line.abs_path, "/crashlab/Assets/CrashLab/Inventory.cs");
}

#[test]
fn embedded_sources_are_read() {
    // Unity's compiler embeds only generated sources (its MonoScript source generator), not the
    // project's files, so source context is there for those only.
    let pdb = pdb();
    let line = pdb.lookup(0x0e, 0x3).unwrap();
    assert!(pdb.source(&line.abs_path).is_none());
    let generated = "/crashlab/Unity.SourceGenerators/Unity.MonoScriptGenerator.MonoScriptInfoGenerator/AssemblyMonoScriptTypes.generated.cs";
    let src = pdb.source(generated).expect("generated source is embedded");
    let (pre, _, post) = flightbox::dotnet::context_lines(src, 3, 5).unwrap();
    assert_eq!(pre.len(), 2);
    assert_eq!(post.len(), 5);
}
