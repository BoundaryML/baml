//! Runs the whole runtime-compile path inside a `wasm32-unknown-unknown`
//! module: builds a host program and its image from source, round-trips the
//! image, compiles a dynamic package at O2 (which exercises the linker's
//! `rayon` paths without threads), and compiles an erroneous one.
//!
//! ```text
//! cargo build --release --target wasm32-unknown-unknown -p baml_native_compile --example wasm_smoke
//! node crates/baml_native_compile/examples/wasm_smoke.mjs \
//!     target/wasm32-unknown-unknown/release/examples/wasm_smoke.wasm
//! ```
//!
//! `prepare` and `compile_twice` return 0 on success and the number of the failed step otherwise;
//! `out_ptr`/`out_len` expose a report. A Rust panic traps the module.

#![allow(unsafe_code)]

use std::{path::Path, sync::Mutex};

use baml_bcu::mir::OptLevel;
use baml_db::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRootKind, SourceRootSpec};
use baml_native_compile::{CompileRequest, HostImage, PackageRef, compile};

static OUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static IMAGE: Mutex<Option<HostImage>> = Mutex::new(None);

fn report(line: &str) {
    if let Ok(mut out) = OUT.lock() {
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
}

fn prepare_steps() -> Result<(), (u32, String)> {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let app = db
        .add_source_root(SourceRootSpec::new("/app", SourceRootKind::Workspace))
        .map_err(|error| (1, error.to_string()))?;
    db.add_or_update_file_in(
        app,
        Path::new("/app/main.baml"),
        "interface Shape { function area(self) -> int throws never }\n\
         const SCALE = 3\n\
         function scaled(s: Shape) -> int throws never { s.area() * SCALE }\n",
    );
    let diagnostics = ProjectDiagnostics::collect(&db);
    let world = CheckedWorld::check(&diagnostics, app)
        .map_err(|refused| (2, format!("{} host errors", refused.errors().len())))?;
    let image = HostImage::build(&world, OptLevel::Two).map_err(|error| (3, error.to_string()))?;
    let bytes = image
        .to_compressed_bytes()
        .map_err(|error| (4, error.to_string()))?;
    report(&format!("image: {} bytes lz4", bytes.len()));
    let image = HostImage::from_bytes(&bytes).map_err(|error| (5, error.to_string()))?;
    if let Ok(mut slot) = IMAGE.lock() {
        *slot = Some(image);
    }
    Ok(())
}

fn compile_steps() -> Result<(), (u32, String)> {
    let guard = IMAGE.lock().map_err(|_| (9, "poisoned".to_owned()))?;
    let image = guard.as_ref().ok_or((9, "call prepare first".to_owned()))?;
    let request = CompileRequest {
        files: vec![(
            "square.baml".to_owned(),
            "class Square { side int\n implements app.Shape { function area(self) -> int throws never { self.side * self.side } } }\n\
             const TEN = Square { side: 10 }\n\
             function run() -> int throws never { app.scaled(TEN) + [1, 2, 3].length() }\n"
                .to_owned(),
        )],
        packages: vec![("app".to_owned(), PackageRef::Host(image.root().raw()))],
        opt: Some(OptLevel::Two),
        ..CompileRequest::default()
    };
    let compiled =
        compile(image, request).map_err(|diagnostics| (6, format!("{diagnostics:?}")))?;
    compiled
        .program
        .validate()
        .map_err(|error| (7, error.to_string()))?;
    report(&format!(
        "compiled: {} funcs, new types {:?}",
        compiled.program.funcs.len(),
        compiled.new_ids().type_defs
    ));

    let request = CompileRequest {
        files: vec![(
            "bad.baml".to_owned(),
            "function Bad() -> int { \"no\" }".to_owned(),
        )],
        ..CompileRequest::default()
    };
    match compile(image, request) {
        Ok(_) => return Err((8, "an erroneous compile succeeded".to_owned())),
        Err(diagnostics) => report(&format!("diagnostic: {}", diagnostics[0].message)),
    }
    Ok(())
}

fn status(result: Result<(), (u32, String)>) -> u32 {
    match result {
        Ok(()) => 0,
        Err((step, message)) => {
            report(&message);
            step
        }
    }
}

/// Build the host program and its image, and keep the decoded image.
#[unsafe(no_mangle)]
pub extern "C" fn prepare() -> u32 {
    status(prepare_steps())
}

/// Run the two compiles against the prepared image.
#[unsafe(no_mangle)]
pub extern "C" fn compile_twice() -> u32 {
    status(compile_steps())
}

#[unsafe(no_mangle)]
pub extern "C" fn out_ptr() -> *const u8 {
    OUT.lock().map_or(std::ptr::null(), |out| out.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn out_len() -> usize {
    OUT.lock().map_or(0, |out| out.len())
}
