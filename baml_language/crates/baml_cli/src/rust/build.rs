//! Compiles the Rust that one program needs into one library file.
//!
//! `.baml/rust/program/<id>/` is a small Cargo workspace of its own, with one
//! crate that depends on the connectors of each package. It is not part of the
//! user's workspace, so it gets copies of the `[profile]` and `[patch]` sections
//! and of the `Cargo.lock`. Next to it is an empty crate that depends on all
//! packages of the project, so that all programs can use the same compiled
//! [`libraries`](super::libraries).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use anyhow::{Context as _, Result, anyhow, bail};
use baml_rust_workspace::package::{STRICT_FEATURE, suffixed, types_crate_name};
use sha2::{Digest as _, Sha256};

use super::{
    CARGO_LOCK, CARGO_TOML, DO_NOT_EDIT, LIB_RS, RustDirs, RustOptions,
    cargo::Cargo,
    files::HomeManifest,
    libraries::Members,
    output::{self, Compiled},
    outside::{Home, OutsidePackage},
    project::{RustPackage, complete, lock},
    read, relative, slashes, write, write_inside,
};
use crate::{
    native_build::NativeBuildConfig,
    native_link::{self, ExtraLinkInputs, NativeOutputKind},
};

/// Result of compiling a program's Rust crates into a staticlib.
pub(crate) struct BuiltRust {
    pub(crate) link: ExtraLinkInputs,
    /// SHA-256 fingerprint of separately linked native inputs computed while
    /// holding the per-program build lock alongside `archive_bytes`, so neither
    /// discovery nor baseline publication reads external library files after
    /// releasing the lock.
    pub(crate) link_fingerprint: Option<String>,
    pub(crate) program_name: String,
    /// Whether Cargo built this archive with workspace-wide feature sharing
    /// (`resolver.feature-unification="workspace"`), so every program in the
    /// workspace compiles each crate with identical resolved features.
    pub(crate) shared_features: bool,
    /// Verified git `HEAD` commit, Rust profile, Cargo configuration
    /// fingerprint, and canonical package dirs whose Rust inputs and watched
    /// files matched `HEAD` BOTH before Cargo started and after Cargo finished.
    pub(crate) verified_head: Option<super::impact::VerifiedHeadBuild>,
    /// Immutable snapshot of the primary staticlib archive bytes read while
    /// holding the per-program build lock, so neither Tier 2 discovery nor
    /// `HEAD` snapshot recording ever re-opens a mutable archive path that
    /// another build could replace concurrently.
    pub(crate) archive_bytes: Option<Vec<u8>>,
    /// Verified `<crate>-<hash>` prefixes of pinned sysroot and BAML SDK
    /// `.rlib`s for this build (`None` when toolchain provenance could not be
    /// verified or collided with a non-SDK crate stem).
    pub(crate) runtime_member_prefixes: Option<BTreeSet<String>>,
    /// Per-package Rust input guards verified before AND after a Tier 2
    /// discovery Cargo build (so discovery refuses to narrow packages edited
    /// during Cargo and the runner can re-check freshness before baking the
    /// narrowed selection into the test driver).
    pub(crate) discovery_guards:
        std::collections::BTreeMap<PathBuf, super::impact::DiscoveryInputGuard>,
}

/// Compiles `packages` for a program whose root package has its home at `home`.
/// `all` also has the packages that only their Rust uses.
pub(crate) fn build(
    packages: &[RustPackage],
    all: &[RustPackage],
    project: &Home,
    output_kind: NativeOutputKind,
    config: &NativeBuildConfig<'_>,
) -> Result<ExtraLinkInputs> {
    Ok(build_program(packages, all, project, output_kind, config)?.link)
}

/// Like [`build`], also returning the compiled `program_<id>` archive name.
pub(crate) fn build_program(
    packages: &[RustPackage],
    all: &[RustPackage],
    project: &Home,
    output_kind: NativeOutputKind,
    config: &NativeBuildConfig<'_>,
) -> Result<BuiltRust> {
    build_program_inner(packages, all, project, output_kind, config, false, None)
}

/// Like [`build_program`], using a distinct discovery program identity so Tier 2
/// incremental discovery never overwrites an ordinary build's archive path.
/// Takes an already-acquired workspace build lock so discovery can serialize
/// `sync_all` + `complete` + Cargo against any concurrent ordinary build.
pub(super) fn build_program_for_discovery(
    packages: &[RustPackage],
    all: &[RustPackage],
    project: &Home,
    config: &NativeBuildConfig<'_>,
    build_lock: Option<std::fs::File>,
    build_locked: bool,
) -> Result<BuiltRust> {
    build_program_inner(
        packages,
        all,
        project,
        NativeOutputKind::Executable,
        config,
        true,
        Some((build_lock, build_locked)),
    )
}

fn build_program_inner(
    packages: &[RustPackage],
    all: &[RustPackage],
    project: &Home,
    output_kind: NativeOutputKind,
    config: &NativeBuildConfig<'_>,
    is_discovery: bool,
    existing_build_lock: Option<(Option<std::fs::File>, bool)>,
) -> Result<BuiltRust> {
    let started = Instant::now();
    let cargo = Cargo::find(config.rust)?;
    let home = &*project.dir;
    let triple = config.target_triple;
    // Hold the exclusive workspace build lock (`.baml/rust/target/.baml-build.lock`)
    // across `complete`, program preparation, Cargo execution, archive capture,
    // linked-library fingerprinting, and pre/post input verification so no
    // concurrent Cargo build (or discovery `sync_all`) can overwrite
    // `.baml/rust/generated/`, `program.dir`, or `.baml/rust/target/` artifacts
    // before this build certifies them. Preparation-only commands (`baml check`,
    // `sync`, `complete`) only acquire `.baml/rust/lock`, so they remain
    // unblocked during Cargo (and any concurrent edit to `.baml/rust/generated/`
    // is detected via `generated_digest` + write stamps).
    let (build_lock, build_locked) = match existing_build_lock {
        Some(existing) => existing,
        None => lock_workspace_build(home)?,
    };
    let manifest = complete(project)?;
    // Two builds of one program write the same crate and lockfiles. Cargo locks
    // only what it compiles. Strict lock order: `build_lock` -> `.baml/rust/lock`.
    let files = lock(home)?;
    let versions = project_lockfile(&cargo, home, &manifest, config.rust.locked)?;
    // The Cargo workspace that has the libraries of every package.
    let every = if manifest.generated.is_empty() {
        RustDirs::of(home).versions()
    } else {
        home.to_path_buf()
    };
    let members = Members::read(&cargo, &every, home)?;
    let profiles = profiles(
        manifest.table.get("profile"),
        &user_crates(&members, project),
    )?;
    let program = Program::write(
        packages,
        home,
        &manifest,
        profiles,
        &members,
        triple,
        config.rust.strict,
        output_kind,
        is_discovery,
    )?;
    lock_program(&cargo, home, &versions, &program.dir, config.rust.locked)?;
    drop(files);

    let is_cross = triple != native_link::host_target_triple();
    if is_cross {
        cargo.add_target(triple)?;
    }
    let profile_enum = super::resolve_profile(project, config.rust.rust_profile)?;
    let profile = profile_enum.as_str();
    // A package that is not for wasm can ask for features that do not compile
    // there, such as the network of `tokio`. Those must not get into a program
    // without that package.
    let can_share =
        triple != native_link::WASM_TARGET_TRIPLE && Cargo::can_share_features(&program.dir);
    let command = |share_features: bool| {
        let mut command = cargo.command(&program.dir);
        command.env(
            RUST_BUILD_LOCK_HOMES_ENV,
            extended_build_lock_homes_env(home),
        );
        command.args(["rustc", "--lib", "--message-format=json-render-diagnostics"]);
        shared_args(&mut command, home, profile, triple, &program.profiles);
        if share_features {
            Cargo::share_features(&mut command);
        }
        if config.rust.locked {
            command.arg("--locked");
        }
        if is_cross && triple != native_link::WASM_TARGET_TRIPLE {
            set_linker(&mut command, triple);
        }
        if output_kind == NativeOutputKind::SharedLibrary && native_link::is_linux(triple) {
            command.env("CARGO_ENCODED_RUSTFLAGS", "-Crelocation-model=pic");
        }
        command.args(["--", "--print=native-static-libs"]);
        command
    };
    let run = |share_features| {
        cargo.run(
            || command(share_features),
            |command| output::run_with_progress(command, config.reporter),
        )
    };
    let mut shared_features = can_share;
    // Verify that `.baml/rust/generated/` still matches the exact crates
    // generated by this invocation's `sync_all` (closing any window between
    // `sync_all` releasing `.baml/rust/lock` and `build_program_inner`
    // acquiring it).
    let generated_matches = || {
        all.iter().all(|pkg| {
            pkg.generated_digest.is_some()
                && super::impact::hash_package_generated_crates(pkg) == pkg.generated_digest
        })
    };
    // Snapshot pre-build content-addressed Tier 1 fingerprints and write stamps
    // BEFORE Cargo runs so post-build verification (both ordinary HEAD
    // recording and Tier 2 discovery) can reject any concurrent source or
    // watched-file edit made while Cargo was compiling.
    let pre_snapshot = if build_locked
        && shared_features
        && output_kind == NativeOutputKind::Executable
        && generated_matches()
    {
        super::impact::snapshot_pre_build_state(
            home,
            all,
            &program.dir,
            triple,
            profile_enum,
            config.rust,
        )
    } else {
        None
    };
    let mut output = run(shared_features)?;
    // Some `build.rs` scripts run a nightly Cargo, which then also believes that
    // it is another one.
    if shared_features && !output.status.success() && output::build_script_failed(&output.stderr) {
        shared_features = false;
        output = run(false)?;
    }
    if !output.status.success() {
        let stderr = output::without_progress(&String::from_utf8_lossy(&output.stderr));
        let hint = is_cross
            .then(|| cross_c_compiler_hint(triple, &stderr))
            .flatten()
            .map(|hint| format!("\n{hint}"))
            .unwrap_or_default();
        let outside = outside_hint(all, home, &stderr);
        bail!(
            "the Rust code does not compile\n\n{}{hint}{outside}",
            stderr.trim()
        );
    }
    let compiled = Compiled::read(&output, &program.name)?;
    // Capture an immutable in-memory copy of the compiled archive while still
    // holding `build_lock` (and BEFORE post-build cleanliness verification)
    // so a concurrent build replacing the archive path afterwards cannot
    // tamper with either Tier 2 discovery or HEAD snapshot recording.
    let target_dir = RustDirs::of(home).target();
    let (candidate_archive_bytes, candidate_link_fingerprint, candidate_runtime_prefixes) =
        if build_locked
            && pre_snapshot.is_some()
            && shared_features
            && output_kind == NativeOutputKind::Executable
            && generated_matches()
        {
            let bytes = compiled
                .link
                .archives
                .first()
                .and_then(|p| std::fs::read(p).ok());
            let freshness = pre_snapshot
                .as_ref()
                .map(|pre| (target_dir.as_path(), pre.started_at()));
            let link_fp = bytes.as_ref().and_then(|_| {
                super::symbol_hash::compute_link_fingerprint(
                    &compiled.link,
                    &compiled.linked_libs,
                    freshness,
                )
                .ok()
            });
            let runtime_prefixes = bytes.as_ref().and_then(|_| {
                let target_libdir = cargo.target_libdir(triple)?;
                super::symbol_hash::collect_verified_runtime_prefixes(
                    &target_libdir,
                    &compiled.sdk_rlib_stems,
                    &compiled.non_sdk_rlib_stems,
                )
            });
            (bytes, link_fp, runtime_prefixes)
        } else {
            (None, None, None)
        };
    // Best-effort recording of content-addressed Tier 1 provenance for
    // workspace-unified executable builds (or read-only pre/post build
    // verification for Tier 2 discovery builds so discovery never promotes an
    // archive captured across a concurrent Rust edit).
    let (verified_head, discovery_guards) = if let Some(pre) = pre_snapshot.as_ref()
        && shared_features
        && output_kind == NativeOutputKind::Executable
        && generated_matches()
    {
        if is_discovery {
            let link_check = candidate_link_fingerprint.as_ref().map(|fp| {
                (
                    compiled.link.clone(),
                    compiled.linked_libs.clone(),
                    fp.clone(),
                )
            });
            let guards = super::impact::verify_discovery_build_inputs(
                home,
                packages,
                all,
                &program.dir,
                triple,
                profile_enum,
                config.rust,
                pre,
                link_check.as_ref(),
                &compiled.dep_info_files,
                &compiled.build_script_dep_info_files,
                &compiled.build_script_outputs,
            );
            (None, guards)
        } else {
            let head = super::impact::record_verified_tier1_inputs(
                home,
                all,
                &program.dir,
                triple,
                profile_enum,
                config.rust,
                pre,
                &compiled.dep_info_files,
                &compiled.build_script_dep_info_files,
                &compiled.build_script_outputs,
            );
            (head, std::collections::BTreeMap::new())
        }
    } else {
        (None, std::collections::BTreeMap::new())
    };
    drop(build_lock);
    let (archive_bytes, link_fingerprint, runtime_member_prefixes) =
        if (!discovery_guards.is_empty()) || verified_head.is_some() {
            (
                candidate_archive_bytes,
                candidate_link_fingerprint,
                candidate_runtime_prefixes,
            )
        } else {
            (None, None, None)
        };
    if compiled.new_crates > 0 {
        config.reporter.spin(
            "Compiled",
            format!(
                "{} Rust crate{} in {:.1}s",
                compiled.new_crates,
                if compiled.new_crates == 1 { "" } else { "s" },
                started.elapsed().as_secs_f64()
            ),
        );
    }
    Ok(BuiltRust {
        link: compiled.link,
        link_fingerprint,
        program_name: program.logical_name,
        shared_features,
        verified_head,
        archive_bytes,
        runtime_member_prefixes,
        discovery_guards,
    })
}

/// Env marker exported to child Cargo processes while `build_program_inner`
/// holds `.baml/rust/target/.baml-build.lock`, storing every ancestor home in
/// a lossless JSON encoding so both direct (`A -> A`) and cross-home
/// (`A -> B -> A`) recursive Cargo builds fail fast even when paths contain
/// platform path-list separators (like `:` on Unix).
const RUST_BUILD_LOCK_HOMES_ENV: &str = "BAML_RUST_LOCK_HOME";

/// Maximum time a nested Cargo build targeting a *different* home waits for
/// that home's workspace build lock before failing fast to break potential
/// cross-process `A -> B` / `B -> A` deadlock cycles.
const NESTED_BUILD_LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const NESTED_BUILD_LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(50);

fn encode_build_lock_homes(homes: &[PathBuf]) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let encoded: Vec<&[u8]> = homes.iter().map(|p| p.as_os_str().as_bytes()).collect();
        let json =
            serde_json::to_string(&encoded).expect("byte-vec JSON serialization cannot fail");
        std::ffi::OsString::from(json)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        let encoded: Vec<Vec<u16>> = homes
            .iter()
            .map(|p| p.as_os_str().encode_wide().collect())
            .collect();
        let json = serde_json::to_string(&encoded).expect("u16-vec JSON serialization cannot fail");
        std::ffi::OsString::from(json)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let encoded: Vec<String> = homes
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let json =
            serde_json::to_string(&encoded).expect("string-vec JSON serialization cannot fail");
        std::ffi::OsString::from(json)
    }
}

fn parse_build_lock_homes(raw: &std::ffi::OsStr) -> Vec<PathBuf> {
    let Some(text) = raw.to_str() else {
        return Vec::new();
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        if let Ok(entries) = serde_json::from_str::<Vec<Vec<u8>>>(text) {
            return entries
                .into_iter()
                .filter(|b| !b.is_empty())
                .map(|b| super::real_path(Path::new(std::ffi::OsStr::from_bytes(&b))))
                .collect();
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt as _;
        if let Ok(entries) = serde_json::from_str::<Vec<Vec<u16>>>(text) {
            return entries
                .into_iter()
                .filter(|w| !w.is_empty())
                .map(|w| super::real_path(Path::new(&std::ffi::OsString::from_wide(&w))))
                .collect();
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        if let Ok(entries) = serde_json::from_str::<Vec<String>>(text) {
            return entries
                .into_iter()
                .filter(|s| !s.is_empty())
                .map(|s| super::real_path(Path::new(&s)))
                .collect();
        }
    }
    // Backwards-compatible fallback for plain single-path / path-list values.
    std::env::split_paths(raw)
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| super::real_path(&p))
        .collect()
}

fn ancestor_build_lock_homes() -> Vec<PathBuf> {
    #[expect(
        clippy::disallowed_methods,
        reason = "detects recursive baml Cargo builds from an ancestor Cargo build script"
    )]
    let Some(raw) = std::env::var_os(RUST_BUILD_LOCK_HOMES_ENV) else {
        return Vec::new();
    };
    parse_build_lock_homes(&raw)
}

fn join_build_lock_homes(mut homes: Vec<PathBuf>, home: &Path) -> std::ffi::OsString {
    let current = super::real_path(home);
    if !homes.contains(&current) {
        homes.push(current);
    }
    encode_build_lock_homes(&homes)
}

fn extended_build_lock_homes_env(home: &Path) -> std::ffi::OsString {
    join_build_lock_homes(ancestor_build_lock_homes(), home)
}

/// Acquire the exclusive workspace build lock (`.baml/rust/target/.baml-build.lock`),
/// returning `(Some(file), true)` when locked, `(None, false)` on lock-less
/// filesystems (`ErrorKind::Unsupported`), or an error if a recursive Cargo
/// build (`A -> A`, `A -> B -> A`, or a cross-process `A -> B` / `B -> A`
/// deadlock) cannot acquire the lock within bounds.
pub(super) fn lock_workspace_build(home: &Path) -> Result<(Option<std::fs::File>, bool)> {
    let target_dir = RustDirs::of(home).target();
    std::fs::create_dir_all(&target_dir)
        .with_context(|| format!("cannot create the folder {}", target_dir.display()))?;
    let path = target_dir.join(".baml-build.lock");
    let file = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    let current = super::real_path(home);
    let ancestors = ancestor_build_lock_homes();
    if ancestors.contains(&current) {
        match file.try_lock() {
            Ok(()) => return Ok((Some(file), true)),
            Err(std::fs::TryLockError::WouldBlock) => {
                bail!(
                    "nested `baml` Cargo build cannot acquire workspace build lock `{}` while an \
                     ancestor Cargo build already holds it",
                    path.display()
                );
            }
            Err(std::fs::TryLockError::Error(error))
                if error.kind() == std::io::ErrorKind::Unsupported =>
            {
                return Ok((None, false));
            }
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("cannot lock {}", path.display()));
            }
        }
    }
    if !ancestors.is_empty() {
        let deadline = Instant::now() + NESTED_BUILD_LOCK_TIMEOUT;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok((Some(file), true)),
                Err(std::fs::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        bail!(
                            "nested `baml` Cargo build timed out waiting for workspace build lock \
                             `{}` (possible cross-workspace build cycle)",
                            path.display()
                        );
                    }
                    std::thread::sleep(NESTED_BUILD_LOCK_POLL);
                }
                Err(std::fs::TryLockError::Error(error))
                    if error.kind() == std::io::ErrorKind::Unsupported =>
                {
                    return Ok((None, false));
                }
                Err(std::fs::TryLockError::Error(error)) => {
                    return Err(error).with_context(|| format!("cannot lock {}", path.display()));
                }
            }
        }
    }
    match file.lock() {
        Ok(()) => Ok((Some(file), true)),
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => Ok((None, false)),
        Err(error) => Err(error).with_context(|| format!("cannot lock {}", path.display())),
    }
}

/// Runs `cargo check` on the Rust that the users of `packages` wrote.
pub(crate) fn check(packages: &[RustPackage], home: &Home, options: RustOptions) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let cargo = Cargo::find(options)?;
    let ids: Vec<String> = packages.iter().map(package_id).collect::<Result<_>>()?;
    let manifest = HomeManifest::read(&home.dir)?;
    let members = Members::read(&cargo, &home.dir, &home.dir)?;
    let profiles = profiles(manifest.table.get("profile"), &user_crates(&members, home))?;
    let host = native_link::host_target_triple();
    let profile = super::resolve_profile(home, options.rust_profile)?;
    let command = || {
        let mut command = cargo.command(&home.dir);
        command.args(["check", "--quiet"]);
        // Share the same Cargo profile and target dir across `check --rust`,
        // `test`, `run`, and `build` so dependencies compile once.
        shared_args(&mut command, &home.dir, profile.as_str(), &host, &profiles);
        if console::colors_enabled_stderr() {
            command.args(["--color", "always"]);
        }
        if options.locked {
            command.arg("--locked");
        }
        for (package, id) in packages.iter().zip(&ids) {
            command.args(["--package", id]);
            if options.strict {
                let types = types_crate_name(&package.name);
                command.args(["--features", &format!("{types}/{STRICT_FEATURE}")]);
            }
        }
        command
    };
    let output = cargo.run(command, |mut command| command.output())?;
    let messages = String::from_utf8_lossy(&output.stderr);
    if !messages.trim().is_empty() {
        #[expect(clippy::print_stderr, reason = "the messages of the Rust compiler")]
        {
            eprintln!("{}", messages.trim_end());
        }
    }
    if !output.status.success() {
        bail!("the Rust code does not compile");
    }
    Ok(())
}

/// The package's own crate for `cargo --package`. Its name alone could also mean
/// a library that it uses.
fn package_id(package: &RustPackage) -> Result<String> {
    let url = url::Url::from_file_path(&package.dir)
        .map_err(|()| anyhow!("{} is not an absolute path", package.dir.display()))?;
    Ok(format!("path+{url}#{}", package.crate_name))
}

/// The crates of all packages that the project uses, so that every command has
/// the same settings for them.
fn user_crates(members: &Members, project: &Home) -> BTreeSet<String> {
    let outside = project.outside().iter().map(OutsidePackage::crate_name);
    members.own().map(str::to_owned).chain(outside).collect()
}

// ── The program crate ────────────────────────────────────────────────────────

/// The crate that everything is packed into.
struct Program {
    dir: PathBuf,
    /// Its `[profile]`.
    profiles: toml::Table,
    /// Physical Cargo crate/archive name (includes discovery isolation suffix
    /// so discovery builds never overwrite an ordinary build's archive path).
    name: String,
    /// Logical package-set identity shared between ordinary builds and Tier 2
    /// discovery builds for symbol-hash comparison.
    logical_name: String,
}

impl Program {
    /// Writes the crate for this combination of packages.
    #[allow(clippy::too_many_arguments)]
    fn write(
        packages: &[RustPackage],
        home: &Path,
        manifest: &HomeManifest,
        profiles: toml::Table,
        members: &Members,
        triple: &str,
        strict: bool,
        output_kind: NativeOutputKind,
        is_discovery: bool,
    ) -> Result<Self> {
        check_names(packages)?;
        // The same packages in another order are the same program.
        let mut connectors: Vec<PathBuf> = packages.iter().map(RustPackage::connectors).collect();
        connectors.sort();
        let mut id = Sha256::new();
        for folder in &connectors {
            id.update(slashes(&relative(home, folder)));
            id.update([0]);
        }
        id.update([u8::from(strict)]);
        // Two platforms, output kinds (e.g. Linux PIC shared libraries vs
        // executables), or Tier 2 discovery builds can run concurrently in the
        // same target directory; keep their staticlib archive identities distinct.
        id.update(triple);
        id.update([0]);
        id.update(match output_kind {
            NativeOutputKind::Executable => "exe",
            NativeOutputKind::SharedLibrary => "cdylib",
        });
        let logical_id = hex::encode(&id.clone().finalize()[..8]);
        if is_discovery {
            id.update(b"\0discovery");
        }
        let id = hex::encode(&id.finalize()[..8]);
        let program = Self {
            profiles,
            dir: RustDirs::of(home).program(&id),
            name: format!("program_{id}"),
            logical_name: format!("program_{logical_id}"),
        };

        let features = if strict { vec![STRICT_FEATURE] } else { vec![] };
        let mut code = format!("// {DO_NOT_EDIT}\n\n");
        let mut dependencies = toml::Table::new();
        for folder in &connectors {
            let name = folder.file_name().expect("the connectors have a folder");
            let name = name.to_string_lossy();
            code.push_str(&format!("extern crate {name};\n"));
            let path = slashes(&relative(&program.dir, folder));
            let mut source = toml::Table::new();
            source.insert("path".into(), path.into());
            source.insert("features".into(), features.clone().into());
            dependencies.insert(name.into_owned(), source.into());
        }
        let name = program.name.clone();
        let mut file = toml::toml! {
            [package]
            name = name
            version = "0.0.0"
            edition = "2024"
            publish = false

            [lib]
            crate-type = ["staticlib"]

            [workspace]
            members = ["every_package"]
        };
        file.insert("dependencies".into(), dependencies.into());
        file.insert("profile".into(), program.profiles.clone().into());
        if let Some(patch) = manifest.table.get("patch") {
            file.insert("patch".into(), with_absolute_paths(patch, home));
        }
        let file = format!("# {DO_NOT_EDIT}\n{}", toml::to_string(&file)?);
        write_inside(home, &program.dir.join(CARGO_TOML), &file)?;
        write_inside(home, &program.dir.join("src").join(LIB_RS), &code)?;

        // Nothing compiles this one. Cargo refuses two crates with the same name
        // and version, and a user's crate can have any name, so it has the id too.
        let folder = program.dir.join("every_package");
        let name = format!("baml_every_package_{id}");
        let mut file = toml::toml! {
            [package]
            name = name
            version = "0.0.0"
            edition = "2024"
            publish = false
        };
        file.insert("dependencies".into(), members.dependencies(&folder).into());
        let file = format!("# {DO_NOT_EDIT}\n{}", toml::to_string(&file)?);
        write_inside(home, &folder.join(CARGO_TOML), &file)?;
        let code = format!("// {DO_NOT_EDIT}\n");
        write_inside(home, &folder.join("src").join(LIB_RS), &code)?;
        Ok(program)
    }
}

fn check_names(packages: &[RustPackage]) -> Result<()> {
    for (index, package) in packages.iter().enumerate() {
        let mut before = packages[..index].iter();
        if let Some(other) =
            before.find(|other| other.name == package.name && other.suffix == package.suffix)
        {
            bail!(
                "two packages of this program are both named `{}`, so their Rust cannot be in one \
                 program: {} and {}",
                package.name,
                other.dir.display(),
                package.dir.display()
            );
        }
    }
    Ok(())
}

/// What every command of baml passes to Cargo for the Rust of the project at
/// `home`, so that Cargo can use what another one compiled: `build.rs`
/// scripts run once. Cargo uses again only what it compiled with the same
/// settings, for the same target.
fn shared_args(
    command: &mut Command,
    home: &Path,
    profile: &str,
    triple: &str,
    profiles: &toml::Table,
) {
    let panic = if triple == native_link::WASM_TARGET_TRIPLE {
        "abort"
    } else {
        "unwind"
    };
    command
        .args(["--profile", profile, "--target", triple, "--target-dir"])
        .arg(RustDirs::of(home).target())
        // Native runtimes catch Rust panics; the wasm runtime is built with
        // `panic = "abort"`, and Rust linked with it has to match.
        .args(["--config", &format!("profile.{profile}.panic=\"{panic}\"")])
        .args(["--config", &format!("profile.{profile}.lto=false")]);
    // The settings of each crate in [`profiles`]. Only the program's own
    // `Cargo.toml` has them.
    let packages = profiles
        .get(profile)
        .and_then(|settings| settings.get("package"))
        .and_then(toml::Value::as_table);
    for (name, settings) in packages.into_iter().flatten() {
        let name = toml::Value::String(name.clone());
        for (key, value) in settings.as_table().into_iter().flatten() {
            let setting = format!("profile.{profile}.package.{name}.{key}={value}");
            command.args(["--config", &setting]);
        }
    }
}

/// The user's profiles, where libraries have no debug info and no incremental
/// cache unless they say so. Both take a lot of disk space.
fn profiles(own: Option<&toml::Value>, user_crates: &BTreeSet<String>) -> Result<toml::Table> {
    let mut profiles = match own {
        Some(profiles) => profiles
            .as_table()
            .context("`profile` is not a table")?
            .clone(),
        None => toml::Table::new(),
    };
    let packages = subtable(subtable(&mut profiles, "dev")?, "package")?;
    let libraries = subtable(packages, "*")?;
    libraries.entry("debug").or_insert(false.into());
    libraries.entry("incremental").or_insert(false.into());
    for name in user_crates {
        subtable(packages, name)?
            .entry("incremental")
            .or_insert(true.into());
    }
    Ok(profiles)
}

/// The table at `key`, which is created if it is missing.
fn subtable<'t>(table: &'t mut toml::Table, key: &str) -> Result<&'t mut toml::Table> {
    table
        .entry(key)
        .or_insert_with(|| toml::Table::new().into())
        .as_table_mut()
        .with_context(|| format!("`{key}` in `[profile]` is not a table"))
}

/// `[patch]`, for a `Cargo.toml` in another folder.
fn with_absolute_paths(patch: &toml::Value, home: &Path) -> toml::Value {
    let mut patch = patch.clone();
    let sources = patch.as_table_mut().into_iter().flatten();
    let libraries = sources.filter_map(|(_, source)| source.as_table_mut());
    for (_, library) in libraries.flatten() {
        if let Some(toml::Value::String(path)) = library.get_mut("path") {
            *path = slashes(&home.join(&*path));
        }
    }
    patch
}

/// Says which of the packages in an error are not the user's to fix.
fn outside_hint(packages: &[RustPackage], home: &Path, stderr: &str) -> String {
    let stderr = stderr.replace('\\', "/");
    let is_named = |package: &&RustPackage| {
        let folder = suffixed(&package.name, package.suffix.as_deref());
        package.suffix.is_some() && RustDirs::names_outside(&stderr, &folder)
    };
    let outside = packages.iter().filter(is_named).map(|package| {
        format!(
            "\n\n`{}` is outside this project, in {}. Its author has to fix it",
            package.name,
            relative(home, &package.dir).display()
        )
    });
    outside.collect()
}

/// The text of the project's `Cargo.lock`, with every library that its packages
/// use.
fn project_lockfile(
    cargo: &Cargo,
    home: &Path,
    manifest: &HomeManifest,
    locked: bool,
) -> Result<String> {
    if manifest.generated.is_empty() {
        return lock_without_rust(cargo, home, locked);
    }
    complete_lockfile(cargo, home, locked)?;
    read(&home.join(CARGO_LOCK))
}

/// Makes the program use the library versions in `versions`, the text of the
/// project's `Cargo.lock`.
fn lock_program(
    cargo: &Cargo,
    home: &Path,
    versions: &str,
    program: &Path,
    locked: bool,
) -> Result<()> {
    copy_lockfile(versions, program)?;
    if locked {
        // The copy never has the program's own crates at first, so `--locked`
        // works only after Cargo has added them. Nothing else may be new.
        complete_lockfile(cargo, program, false)?;
        let added = added_libraries(versions, &read(&program.join(CARGO_LOCK))?)?;
        if !added.is_empty() {
            bail!(
                "`--locked` is set, and the program needs Rust libraries that are not in {}: {}",
                home.join(CARGO_LOCK).display(),
                added.join(", ")
            );
        }
    }
    Ok(())
}

/// The `Cargo.lock` of a project that has no Rust, but uses packages that do.
/// Cargo cannot write it, because there is no `Cargo.toml` for it.
fn lock_without_rust(cargo: &Cargo, home: &Path, locked: bool) -> Result<String> {
    let path = home.join(CARGO_LOCK);
    let before = if path.is_file() {
        read(&path)?
    } else {
        "version = 4\n".to_owned()
    };
    let versions = RustDirs::of(home).versions();
    copy_lockfile(&before, &versions)?;
    complete_lockfile(cargo, &versions, false)?;
    let after = only_libraries(&read(&versions.join(CARGO_LOCK))?);
    if home.join(CARGO_TOML).is_file() {
        // The lockfile is of something else, so baml leaves it alone. It still
        // has to have every library for `--locked`.
        let added = added_libraries(&before, &after)?;
        if locked && !added.is_empty() {
            let more = match added.len() {
                ..=3 => String::new(),
                n => format!(" and {} more", n - 3),
            };
            bail!(
                "`--locked` is set, and the program needs Rust libraries that are not in {}: \
                 {}{more}. baml does not change that file, because the {CARGO_TOML} next to it \
                 has nothing to do with BAML",
                path.display(),
                added[..added.len().min(3)].join(", ")
            );
        }
        return Ok(after);
    }
    if after != before {
        if locked {
            bail!(
                "`--locked` is set, and {} would have to change",
                path.display()
            );
        }
        write_inside(home, &path, &after)?;
    }
    Ok(after)
}

/// A lockfile without the crates that are folders, such as those that baml
/// writes.
fn only_libraries(lockfile: &str) -> String {
    const PACKAGE: &str = "[[package]]\n";
    let mut parts = lockfile.split(PACKAGE);
    let start = parts.next().unwrap_or_default().to_owned();
    let mut libraries = start;
    for part in parts.filter(|part| part.contains("\nsource = ")) {
        libraries.push_str(PACKAGE);
        libraries.push_str(part.trim_end());
        libraries.push_str("\n\n");
    }
    libraries.truncate(libraries.trim_end().len());
    libraries.push('\n');
    libraries
}

/// Adds what is missing to the `Cargo.lock` in `dir`, as Cargo would in a build.
/// With `locked`, stops if anything is.
fn complete_lockfile(cargo: &Cargo, dir: &Path, locked: bool) -> Result<()> {
    let command = || {
        let mut command = cargo.command(dir);
        command.args(["update", "--workspace", "--quiet"]);
        if locked {
            command.arg("--locked");
        }
        command
    };
    let output = cargo.run(command, |mut command| command.output())?;
    if !output.status.success() {
        bail!(
            "cannot find versions for the Rust libraries of {}\n\n{}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Starts the program's `Cargo.lock` with `versions`, the project's. Cargo adds
/// the program's own crates to it, so what was copied is remembered next to it.
fn copy_lockfile(versions: &str, program: &Path) -> Result<()> {
    let lockfile = program.join(CARGO_LOCK);
    let copied = program.join("copied.lock");
    if !lockfile.is_file() || std::fs::read_to_string(&copied).ok().as_deref() != Some(versions) {
        write(&lockfile, versions)?;
        write(&copied, versions)?;
    }
    Ok(())
}

/// The downloaded libraries in the lockfile `program` that are not the same in
/// the lockfile `project`.
fn added_libraries(project: &str, program: &str) -> Result<Vec<String>> {
    let libraries = |lockfile: &str| -> Result<Vec<[String; 4]>> {
        let lockfile: toml::Table = lockfile.parse().context("cannot read a `Cargo.lock`")?;
        let packages = lockfile.get("package").and_then(toml::Value::as_array);
        let text = |package: &toml::Value, key| {
            let value = package.get(key).and_then(toml::Value::as_str);
            value.unwrap_or_default().to_owned()
        };
        Ok(packages
            .into_iter()
            .flatten()
            .filter(|package| package.get("source").is_some())
            .map(|package| ["name", "version", "source", "checksum"].map(|key| text(package, key)))
            .collect())
    };
    let known = libraries(project)?;
    Ok(libraries(program)?
        .into_iter()
        .filter(|library| !known.contains(library))
        .map(|[name, version, ..]| format!("{name} {version}"))
        .collect())
}

// ── Other platforms ──────────────────────────────────────────────────────────

/// Links build scripts' test programs for `triple` with baml's own linker,
/// unless the user has chosen one.
fn set_linker(command: &mut Command, triple: &str) {
    let name = format!("{}_LINKER", cargo_target_env_prefix(triple));
    if native_link::non_empty_os_var(&name).is_none()
        && native_link::is_linux(triple)
        && let Ok(lld) = native_link::resolve_baml_lld()
    {
        command.env(name, lld);
    }
}

/// Compute Cargo's target-specific env var prefix for `target_triple`, e.g.
/// `x86_64-unknown-linux-musl` -> `CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL`.
fn cargo_target_env_prefix(target_triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}",
        target_triple.to_ascii_uppercase().replace('-', "_")
    )
}

fn cross_c_compiler_hint(target_triple: &str, stderr: &str) -> Option<String> {
    let missing_c_tool = stderr.contains("failed to find tool")
        || stderr.contains("ToolNotFound")
        || (stderr.contains("cc::Build") && stderr.contains("not found"));
    if !missing_c_tool {
        return None;
    }
    let cc_var = format!("CC_{}", target_triple.replace('-', "_"));
    let zig_target = target_triple.replace("-unknown-", "-");
    Some(format!(
        "hint: a Rust dependency compiles C/C++ code for `{target_triple}` via `cc`, \
         which requires a cross C compiler. Install the target cross-compiler (e.g. \
         `{target_triple}-gcc`) or set `{cc_var}=\"zig cc -target {zig_target}\"` \
         (target-scoped so host build scripts and proc-macros keep using the host compiler)."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_c_compiler_hint_triggers_only_for_missing_cc_tool() {
        let hint = cross_c_compiler_hint(
            "aarch64-unknown-linux-gnu",
            "error occurred in cc-rs: failed to find tool \"aarch64-linux-gnu-gcc\": No such file",
        )
        .expect("should produce hint");
        assert!(hint.contains("CC_aarch64_unknown_linux_gnu"), "{hint}");
        assert!(hint.contains("zig cc -target aarch64-linux-gnu"), "{hint}");
        assert_eq!(
            cross_c_compiler_hint(
                "aarch64-unknown-linux-gnu",
                "error[E0308]: mismatched types"
            ),
            None
        );
    }

    #[test]
    fn a_program_starts_with_the_lockfile_of_the_project() {
        let program = tempfile::tempdir().unwrap();
        let lockfile = program.path().join(CARGO_LOCK);
        copy_lockfile("one", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "one");

        write(&lockfile, "one and the program").unwrap();
        copy_lockfile("one", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "one and the program");

        std::fs::remove_file(&lockfile).unwrap();
        copy_lockfile("one", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "one");

        copy_lockfile("two", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "two");
    }

    #[test]
    fn only_downloaded_libraries_count_as_added() {
        let library = |name: &str, version: &str| {
            format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
                 source = \"registry+https://example.com\"\nchecksum = \"{version}\"\n"
            )
        };
        let project = library("serde", "1.0.0") + &library("itoa", "1.0.0");
        let own = "[[package]]\nname = \"program_1\"\nversion = \"0.0.0\"\n";
        let same = library("serde", "1.0.0") + own;
        assert!(added_libraries(&project, &same).unwrap().is_empty());

        let other = library("serde", "1.0.1") + own + &library("ryu", "1.0.0");
        let added = added_libraries(&project, &other).unwrap();
        assert_eq!(added, ["serde 1.0.1", "ryu 1.0.0"]);
    }

    #[test]
    fn cargo_target_env_prefix_formats_triples_for_cargo() {
        assert_eq!(
            cargo_target_env_prefix("x86_64-unknown-linux-musl"),
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL"
        );
        assert_eq!(
            cargo_target_env_prefix("aarch64-unknown-linux-gnu"),
            "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU"
        );
    }

    #[test]
    fn build_lock_homes_preserves_every_ancestor_for_cross_home_cycles() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let real_a = super::super::real_path(dir_a.path());
        let real_b = super::super::real_path(dir_b.path());

        let env_after_a = join_build_lock_homes(Vec::new(), dir_a.path());
        let parsed_after_a = parse_build_lock_homes(&env_after_a);
        assert_eq!(parsed_after_a, vec![real_a.clone()]);

        let env_after_b = join_build_lock_homes(parsed_after_a, dir_b.path());
        let parsed_after_b = parse_build_lock_homes(&env_after_b);
        assert_eq!(parsed_after_b, vec![real_a.clone(), real_b.clone()]);
        assert!(parsed_after_b.contains(&real_a));
        assert!(parsed_after_b.contains(&real_b));

        // Re-adding an ancestor does not duplicate entries.
        let env_after_a_again = join_build_lock_homes(parsed_after_b, dir_a.path());
        assert_eq!(
            parse_build_lock_homes(&env_after_a_again),
            vec![real_a.clone(), real_b]
        );

        // Paths containing platform path-list separators (`:` on Unix) remain
        // lossless and preserve every ancestor home.
        #[cfg(unix)]
        {
            let colon_dir = dir_a.path().join("with:colon");
            std::fs::create_dir_all(&colon_dir).unwrap();
            let real_colon = super::super::real_path(&colon_dir);
            let env_with_colon = join_build_lock_homes(vec![real_a.clone()], &colon_dir);
            assert_eq!(
                parse_build_lock_homes(&env_with_colon),
                vec![real_a, real_colon]
            );
        }
    }
}
