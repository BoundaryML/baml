//! The pack-time manifest: facts about exported functions that the run-time
//! export table does not carry, computed by `baml pack --shared` from the
//! linked MIR and linked into the library as two symbols,
//! `baml_boundary_manifest` (UTF-8 JSON bytes) and
//! `baml_boundary_manifest_len` (`usize`).
//!
//! **Seam.** Track A owns the content (what goes in, how `baml_cli`
//! computes it); track B owns how `baml_cli` links it. The format is
//! private to one build: the library and the manifest always come from the
//! same `baml pack` run.
//!
//! ```json
//! {"version": 1,
//!  "functions": [{"qualified_name": "...", "may_wait": true}, ...]}
//! ```
//! `functions[i]` describes export-table entry `i`.

use serde_json::Value as Json;

pub const MANIFEST_VERSION: u64 = 1;

/// Facts about one export-table entry.
#[derive(Clone, Debug, Default)]
pub struct FunctionFacts {
    pub qualified_name: Option<String>,
    /// True when the function can sleep, await, spawn, do I/O, call a
    /// function value or a Rust `async` function, transitively.
    pub may_wait: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub functions: Vec<FunctionFacts>,
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let j: Json = serde_json::from_slice(bytes).map_err(|e| format!("bad manifest: {e}"))?;
        if j.get("version").and_then(Json::as_u64) != Some(MANIFEST_VERSION) {
            return Err("unsupported boundary manifest version".to_string());
        }
        let functions = j
            .get("functions")
            .and_then(Json::as_array)
            .map(|fs| {
                fs.iter()
                    .map(|f| FunctionFacts {
                        qualified_name: f
                            .get("qualified_name")
                            .and_then(Json::as_str)
                            .map(str::to_string),
                        may_wait: f.get("may_wait").and_then(Json::as_bool).unwrap_or(true),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self { functions })
    }

    pub fn function(&self, export_index: usize) -> Option<&FunctionFacts> {
        self.functions.get(export_index)
    }
}
