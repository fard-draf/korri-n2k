//! Cargo build script: generates PGN structures and lookup tables.
#![allow(clippy::all)]
// Re-export the core module from src/core.rs so build_core can reuse it
#[path = "src/core.rs"]
mod core;

mod build_core;
use crate::build_core::{
    conf::*, domain::Manifest, errors::BuildError, gen_lookups::run_lookup_gen,
    gen_pgns::run_pgns_gen,
};

use std::fs;
use std::path::PathBuf;
use std::str::FromStr;

// This build script is the core of the code generation pipeline for korri-n2k.
// It reads PGN (Packet Group Number) definitions from JSON files and produces the
// corresponding Rust data structures plus their `PgnData` implementations
// (serialization and deserialization).
//
// The architecture intentionally separates declarative data definitions (JSON) from their
// runtime manipulation (serialization/deserialization engines in `src/frame/codec/`).
// This script bridges both sides.

//==================================================================================MAIN
fn main() {
    // Returning the error from `main` would print its `Debug` form, not its message.
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), BuildError> {
    // Tell Cargo to rerun this script whenever one of these files changes.
    println!("cargo:rerun-if-changed=build.rs");
    // The generator itself, not just its inputs: editing build_core/ otherwise left
    // stale generated code behind and produced errors that matched no source.
    println!("cargo:rerun-if-changed=build_core");
    println!("cargo:rerun-if-changed=build_core/var/pgn_manifest.json");
    println!("cargo:rerun-if-changed=build_core/var/canboat.json");
    // Without this, pointing the variable at another manifest reused the previous generated code.
    println!("cargo:rerun-if-env-changed=KORRI_N2K_MANIFEST_PATH");

    // 1. Load the manifest to know which PGNs must be generated.
    // Priority order:
    //   1. KORRI_N2K_MANIFEST_PATH environment variable (absolute or relative path)
    //   2. `full-pgns` Cargo feature: bundled manifest with every supported PGN
    //   3. Default manifest shipped with the crate
    let default_manifest_path =
        PathBuf::from_str(PGN_MANIFEST_PATH).map_err(|_| BuildError::ReadPath {
            path: PGN_MANIFEST_PATH,
        })?;

    // Cargo exposes enabled features to build scripts as `CARGO_FEATURE_<NAME>` vars.
    let full_pgns = std::env::var_os("CARGO_FEATURE_FULL_PGNS").is_some();

    let feature_manifest_path = if full_pgns {
        println!("cargo:rerun-if-changed={}", PGN_MANIFEST_FULL_PATH);
        Some(
            PathBuf::from_str(PGN_MANIFEST_FULL_PATH).map_err(|_| BuildError::ReadPath {
                path: PGN_MANIFEST_FULL_PATH,
            })?,
        )
    } else {
        None
    };

    // `var_os`: a non-UTF-8 path is still a path, `var().ok()` silently dropped it.
    let user_manifest_path = std::env::var_os("KORRI_N2K_MANIFEST_PATH").map(PathBuf::from);

    // No fallback: a missing file (or an empty variable) fails below with `ReadFile`,
    // so a typo never builds the default PGN set unnoticed.
    let manifest_path = if let Some(path) = user_manifest_path {
        println!(
            "cargo:warning=Using custom pgn_manifest.json from {:?}",
            path
        );
        println!("cargo:rerun-if-changed={}", path.display());
        path
    } else if let Some(path) = feature_manifest_path {
        println!(
            "cargo:warning=full-pgns feature enabled: generating every supported PGN from {}",
            PGN_MANIFEST_FULL_PATH
        );
        path
    } else {
        println!("cargo:warning=Using default pgn_manifest");
        default_manifest_path
    };

    let manifest_string =
        std::fs::read_to_string(&manifest_path).map_err(|e| BuildError::ReadFile {
            path: manifest_path.to_path_buf(),
            source: e,
        })?;
    let manifest: Manifest = serde_json::from_str(&manifest_string)?;
    let pgns_to_generate: Vec<u32> = manifest.pgns.iter().map(|p| p.id).collect();

    // `protocol::management::iso_name` imports `Pgn60928` unconditionally: without it
    // the crate fails with an `unresolved import` that never mentions the manifest.
    if !pgns_to_generate.contains(&REQUIRED_PGN) {
        return Err(BuildError::RequiredPgnMissing { pgn: REQUIRED_PGN });
    }

    // 2. Load the PGN database.
    let canboat_doc_path =
        PathBuf::from_str(CANBOAT_DOC_PATH).map_err(|_| BuildError::ReadPath {
            path: CANBOAT_DOC_PATH,
        })?;

    let canboat_doc_string =
        std::fs::read_to_string(&canboat_doc_path).map_err(|e| BuildError::ReadFile {
            path: canboat_doc_path,
            source: e,
        })?;
    let canboat_value: serde_json::Value = serde_json::from_str(&canboat_doc_string)?;

    // 3. Iterate over the manifest and generate code for every lookup table and requested PGN.
    let buffer_pgn_code: String = run_pgns_gen(&canboat_value, pgns_to_generate.clone())?;
    let buffer_lookup_code = run_lookup_gen(&canboat_value, &pgns_to_generate)?;

    // 4. Write the generated code into `OUT_DIR`.
    // The `include!` macro in `src/pgn/generated.rs` will pull it in at compile time.
    let out_dir_str = std::env::var("OUT_DIR").map_err(|e| BuildError::OutDirErr { source: e })?;
    let dest_path = PathBuf::from(out_dir_str);
    let pgn_file_path = dest_path.join(OUT_DIR_PGN_FILE_NAME);
    let lookup_file_path = dest_path.join(OUT_DIR_ENUM_FILE_NAME);

    fs::write(&pgn_file_path, &buffer_pgn_code).map_err(|e| BuildError::WriteFile {
        path: pgn_file_path,
        source: e,
    })?;

    fs::write(&lookup_file_path, &buffer_lookup_code).map_err(|e| BuildError::WriteFile {
        path: lookup_file_path,
        source: (e),
    })?;

    Ok(())
}
