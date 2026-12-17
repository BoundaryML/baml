//! Cargo checks the real graph once. Keep each library's rustc invocation
//! under its stable crate ID so we can revisit HIR only for reachable calls.
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use hir::def_id::{DefId, LOCAL_CRATE};
use rustc_driver::{Callbacks, Compilation};
use rustc_middle::ty::{Instance, TyCtxt};

use crate::{Result, ir::Function};

fn dir() -> PathBuf {
    env::var_os("BAML_PORT_DIR").unwrap().into()
}

fn invocation(id: u64) -> PathBuf {
    dir().join(format!("crate-{id}"))
}

// Keep the source modules and include files used by rustc, not a recursive
// copy of the checkout. Cargo will regenerate OUT_DIR for the staged crate.
pub fn record_inputs(tcx: TyCtxt<'_>, name: &str) -> Result<()> {
    let generated = env::var_os("OUT_DIR").map(PathBuf::from);
    let files = tcx
        .sess
        .source_map()
        .files()
        .iter()
        .filter(|file| file.is_real_file() && !file.is_imported())
        .map(|file| file.name.prefer_local_unconditionally().to_string())
        .filter(|file| {
            !generated
                .as_ref()
                .is_some_and(|out| Path::new(file).starts_with(out))
        })
        .collect::<Vec<_>>();
    fs::write(dir().join(name), files.join("\0")).map_err(|e| e.to_string())
}

pub fn registered_bstr(id: u64) -> bool {
    let Ok(path) = env::var("BAML_PORT_BSTR") else {
        return false;
    };
    let manifest = format!("CARGO_MANIFEST_DIR={path}");
    fs::read_to_string(invocation(id)).is_ok_and(|record| {
        record
            .split('\0')
            .skip(1)
            .take_while(|s| !s.is_empty())
            .any(|s| s == manifest)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    Direct,
    Count,
    EscapeDisplay,
    Unescape,
}

impl Projection {
    fn tag(self) -> &'static str {
        match self {
            Self::Direct => "",
            Self::Count => "count_",
            Self::EscapeDisplay => "display_",
            Self::Unescape => "unescape_",
        }
    }
}

pub fn has_source(tcx: TyCtxt<'_>, instance: Instance<'_>) -> bool {
    has_crate(tcx, instance.def_id())
}

pub fn has_crate(tcx: TyCtxt<'_>, id: DefId) -> bool {
    env::var_os("BAML_PORT_DIR").is_some()
        && invocation(tcx.stable_crate_id(id.krate).as_u64()).is_file()
}

// DefIds are session-local. Only the stable crate and definition hashes
// plus concrete type arguments cross the compiler process boundary.
#[derive(Clone)]
pub struct Request {
    pub projection: Projection,
    krate: u64,
    item: u64,
    args: String,
}

impl Request {
    pub fn new<'tcx>(
        tcx: TyCtxt<'tcx>,
        instance: Instance<'tcx>,
        projection: Projection,
    ) -> Result<Self> {
        let hash = tcx.def_path_hash(instance.def_id());
        // Registered APIs have a fixed concrete signature, checked at the call site.
        let args = if matches!(projection, Projection::Direct | Projection::Count) {
            crate::encode::args(tcx, instance.args)
                .map_err(|e| format!("{e} in `{}`", tcx.def_path_str(instance.def_id())))?
        } else {
            String::new()
        };
        Ok(Self {
            projection,
            krate: hash.stable_crate_id().as_u64(),
            item: hash.local_hash().as_u64(),
            args,
        })
    }

    pub fn prefix(&self) -> String {
        let args = if self.args.is_empty() || self.args == "0" {
            String::new()
        } else {
            crate::encode::digest(&self.args)
        };
        format!(
            "__port_{:x}_{:x}_{args}_{}",
            self.krate,
            self.item,
            self.projection.tag()
        )
    }

    pub fn resolve<'tcx>(&self, tcx: TyCtxt<'tcx>) -> Result<Instance<'tcx>> {
        let id = tcx
            .hir_body_owners()
            .find(|&id| tcx.def_path_hash(id.to_def_id()).local_hash().as_u64() == self.item)
            .ok_or_else(|| {
                format!(
                    "missing dependency function in `{}`",
                    tcx.crate_name(LOCAL_CRATE)
                )
            })?;
        let args = if self.args.is_empty() {
            Vec::new()
        } else {
            crate::encode::decode_args(tcx, &self.args)?
        };
        Ok(Instance::new_raw(id.to_def_id(), tcx.mk_args(&args)))
    }
}

// Never dump the environment: only forward Cargo's compilation context.
fn record(flags: &[String], id: u64) -> io::Result<()> {
    let mut fields = vec![env::current_dir()?.to_string_lossy().into_owned()];
    for (key, value) in env::vars_os() {
        let Some(key) = key.to_str() else { continue };
        if key.starts_with("CARGO_PKG_")
            || matches!(
                key,
                "CARGO_MANIFEST_DIR" | "CARGO_MANIFEST_PATH" | "CARGO_CRATE_NAME" | "OUT_DIR"
            )
        {
            fields.push(format!("{key}={}", value.to_string_lossy()));
        }
    }
    fields.push(String::new());
    fields.extend_from_slice(flags);
    fs::write(invocation(id), fields.join("\0"))
}

fn replay(request: &Request) -> Result<()> {
    let output = dir().join(format!("{}.baml", request.prefix()));
    if output.exists() {
        return Ok(());
    }
    let error = dir().join(format!("{}.error", request.prefix()));
    let invocation = fs::read_to_string(invocation(request.krate)).map_err(|e| e.to_string())?;
    let mut fields = invocation.split('\0');
    let mut cmd = Command::new(env::current_exe().map_err(|e| e.to_string())?);
    cmd.current_dir(fields.next().unwrap());
    for pair in fields.by_ref().take_while(|s| !s.is_empty()) {
        let (key, value) = pair.split_once('=').ok_or("invalid Cargo context")?;
        cmd.env(key, value);
    }
    // Cargo isn't consuming the replay. Keep compiler diagnostics readable
    // and avoid mixing its JSON artifact notifications into port errors.
    let result = cmd
        .args(
            fields.filter(|arg| !arg.starts_with("--json=") && !arg.starts_with("--error-format=")),
        )
        .env("BAML_PORT_ITEM", request.item.to_string())
        .env("BAML_PORT_PROJECTION", request.projection.tag())
        .env("BAML_PORT_ARGS", &request.args)
        .env("BAML_PORT_ERROR", &error)
        .output()
        .map_err(|e| e.to_string())?;
    if !result.status.success() {
        // Report the port error, not the warnings the replayed rustc printed
        // first. A compiler crash leaves only its diagnostics.
        let message = fs::read_to_string(&error)
            .unwrap_or_else(|_| String::from_utf8_lossy(&result.stderr).into_owned());
        return Err(format!("dependency extraction failed: {message}"));
    }
    if !output.is_file() {
        return Err("dependency did not produce BAML".into());
    }
    Ok(())
}

pub fn dependencies(
    requests: impl Iterator<Item = Request>,
    helpers: impl Iterator<Item = Function>,
) -> Result<()> {
    for helper in helpers {
        let path = dir().join(format!("{}.baml", helper.name));
        let text = crate::baml_codegen::render([helper.baml()]).map_err(|e| e.to_string())?;
        fs::write(path, text).map_err(|e| e.to_string())?;
    }
    for request in requests {
        replay(&request)?;
    }
    Ok(())
}

struct Wrapper {
    formats: crate::format::Templates,
    flags: Vec<String>,
    root: bool,
    build_script: bool,
    replay: bool,
    result: Result<()>,
}

impl Wrapper {
    fn analyze(&mut self, tcx: TyCtxt<'_>) -> Result<()> {
        if self.build_script {
            return record_inputs(tcx, "build.inputs");
        }
        let krate = tcx.stable_crate_id(LOCAL_CRATE).as_u64();
        if !self.root && !self.replay {
            record(&self.flags, krate).map_err(|e| e.to_string())?;
            return crate::drops::record(tcx);
        }
        if self.root && env::var("BAML_PORT_FUNCTION").as_deref() == Ok("probe:") {
            let report = crate::probe_tests(tcx, std::mem::take(&mut self.formats))?;
            return fs::write(dir().join("probe.tsv"), report).map_err(|e| e.to_string());
        }
        let request = if self.replay {
            Some(Request {
                projection: [
                    Projection::Direct,
                    Projection::Count,
                    Projection::EscapeDisplay,
                    Projection::Unescape,
                ]
                .into_iter()
                .find(|p| env::var("BAML_PORT_PROJECTION").as_deref() == Ok(p.tag()))
                .ok_or("invalid dependency projection")?,
                krate,
                item: env::var("BAML_PORT_ITEM")
                    .unwrap()
                    .parse()
                    .map_err(|_| "invalid dependency ID")?,
                args: env::var("BAML_PORT_ARGS").unwrap(),
            })
        } else {
            None
        };
        if let Some(req) = &request
            && matches!(
                req.projection,
                Projection::EscapeDisplay | Projection::Unescape
            )
        {
            let items = crate::native::codec(tcx, req.projection, &req.prefix())?;
            let text = crate::baml_codegen::render(items).map_err(|e| e.to_string())?;
            return fs::write(dir().join(format!("{}.baml", req.prefix())), text)
                .map_err(|e| e.to_string());
        }
        let mut program = crate::extract(
            tcx,
            &env::var("BAML_PORT_FUNCTION").unwrap(),
            request.as_ref(),
            std::mem::take(&mut self.formats),
        )?;
        // Dependency replays can each reference the same ADT. Emit one
        // definition and reject incompatible declarations rather than shadowing.
        for (name, decl) in std::mem::take(&mut program.declarations) {
            let path = dir().join(format!("type-{name}.baml"));
            let text = crate::baml_codegen::render([decl.baml(name.clone())])
                .map_err(|e| e.to_string())?;
            if path.exists() && fs::read_to_string(&path).map_err(|e| e.to_string())? != text {
                return Err(format!("conflicting declarations for `{name}`"));
            }
            fs::write(path, text).map_err(|e| e.to_string())?;
        }
        let mut text = program.emit().map_err(|e| e.to_string())?;
        if let Some(request) = request {
            return fs::write(dir().join(format!("{}.baml", request.prefix())), text)
                .map_err(|e| e.to_string());
        }
        let mut parts = Vec::new();
        for entry in fs::read_dir(dir()).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|ext| ext == "baml") {
                parts.push(path);
            }
        }
        parts.sort();
        for path in parts {
            text.push('\n');
            text.push_str(&fs::read_to_string(path).map_err(|e| e.to_string())?);
        }
        fs::write(dir().join("output.baml"), text).map_err(|e| e.to_string())
    }
}

impl Callbacks for Wrapper {
    fn after_expansion<'tcx>(
        &mut self,
        _: &rustc_interface::interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> Compilation {
        if self.root || self.replay {
            self.formats.collect(tcx);
        }
        Compilation::Continue
    }

    fn after_analysis<'tcx>(
        &mut self,
        _: &rustc_interface::interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> Compilation {
        self.result = self.analyze(tcx);
        if self.replay {
            Compilation::Stop
        } else {
            Compilation::Continue
        }
    }
}

/// Whether this invocation compiles the selected target: the session that
/// ports it.
fn is_root(flags: &[String]) -> bool {
    env::var_os("CARGO_PRIMARY_PACKAGE").is_some()
        && flags.iter().any(|a| a == "--test") == (env::var("BAML_PORT_TESTS").unwrap() == "1")
        && flags.iter().any(|arg| {
            arg.ends_with(".rs")
                && Path::new(arg).canonicalize().ok() == Some(PathBuf::from(env::var_os("BAML_PORT_ROOT").unwrap()))
        })
}

/// `--mir` under Cargo: every crate is checked against the MIR sysroot with
/// its MIR encoded unoptimized, so the selected target's session can lower
/// any function it reaches, in dependencies and std alike.
fn run_mir(mut flags: Vec<String>) -> ExitCode {
    if !flags.iter().any(|arg| arg.ends_with(".rs")) {
        return match Command::new(&flags[0]).args(&flags[1..]).status() {
            Ok(s) if s.success() => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    flags.extend([
        "--sysroot".into(),
        env::var("BAML_PORT_MIR_SYSROOT").unwrap(),
        "-Zalways-encode-mir".into(),
        "-Zmir-opt-level=0".into(),
        "-Zinline-mir=no".into(),
        "-Zub-checks=no".into(),
    ]);
    struct Port {
        root: bool,
        result: Result<()>,
    }
    impl Callbacks for Port {
        fn after_analysis<'tcx>(
            &mut self,
            _: &rustc_interface::interface::Compiler,
            tcx: TyCtxt<'tcx>,
        ) -> Compilation {
            if self.root {
                self.result = crate::mir::port(tcx, &env::var("BAML_PORT_FUNCTION").unwrap())
                    .and_then(|source| fs::write(dir().join("output.baml"), source).map_err(|e| e.to_string()));
            }
            Compilation::Continue
        }
    }
    let mut port = Port { root: is_root(&flags), result: Ok(()) };
    rustc_driver::run_compiler(&flags, &mut port);
    if let Err(err) = port.result {
        let _ = fs::write(dir().join("error"), &err);
        eprintln!("{err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

pub fn run() -> ExitCode {
    let mut flags: Vec<_> = env::args().skip(1).collect();
    if env::var_os("BAML_PORT_MIR").is_some() {
        return run_mir(flags);
    }
    let replay = env::var_os("BAML_PORT_ITEM").is_some();
    let build_script = !replay
        && env::var_os("BAML_PORT_BUILD_SCRIPT").is_some_and(|script| {
            flags.iter().any(|arg| {
                arg.ends_with(".rs")
                    && Path::new(arg)
                        .canonicalize()
                        .is_ok_and(|path| path.as_os_str() == script)
            })
        });
    if !replay {
        // Only the selected binary's build script needs an input inventory.
        if !flags.iter().any(|arg| arg.ends_with(".rs"))
            || flags
                .iter()
                .any(|s| s == "proc-macro" || (s == "build_script_build" && !build_script))
        {
            return match Command::new(&flags[0]).args(&flags[1..]).status() {
                Ok(s) if s.success() => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            };
        }
        flags.extend(["--sysroot".into(), env::var("BAML_PORT_SYSROOT").unwrap()]);
    }
    let root = !replay && is_root(&flags);
    let mut wrapper = Wrapper {
        formats: crate::format::Templates::default(),
        flags: flags.clone(),
        root,
        build_script,
        replay,
        result: Ok(()),
    };
    rustc_driver::run_compiler(&flags, &mut wrapper);
    if let Err(err) = wrapper.result {
        if root {
            let _ = fs::write(dir().join("error"), &err);
        }
        if let Some(path) = env::var_os("BAML_PORT_ERROR").filter(|_| replay) {
            let _ = fs::write(path, &err);
        }
        eprintln!("{err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
