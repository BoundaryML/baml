//! Compiles the Rust that one program needs into one library file.
//!
//! `.baml/rust/program/<id>/` is a small Cargo workspace of its own, with one
//! crate that depends on the connectors of each package. It is not part of the
//! user's workspace, so it gets copies of the `[profile]` and `[patch]` sections
//! and of the `Cargo.lock`.

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use anyhow::{Context as _, Result, anyhow, bail};
use baml_rust_workspace::package::{STRICT_FEATURE, types_crate_name};
use sha2::{Digest as _, Sha256};

use super::{
    CARGO_LOCK, CARGO_TOML, LIB_RS, RUST_DIR, RustOptions,
    cargo::Cargo,
    files::HomeManifest,
    output::{self, Compiled},
    project::{RustPackage, complete, homes},
    read, relative, slashes, write,
};
use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    native_link::{self, ExtraLinkInputs, NativeOutputKind},
};

const DO_NOT_EDIT: &str = "Written by baml. Your changes would be lost.";

/// Compiles `packages` for a program whose root package has its home at `home`.
pub(crate) fn build(
    packages: &[RustPackage],
    home: &Path,
    output_kind: NativeOutputKind,
    config: &NativeBuildConfig<'_>,
) -> Result<ExtraLinkInputs> {
    let started = Instant::now();
    let cargo = Cargo::find(config.rust)?;
    for other in homes(packages) {
        complete(other)?;
    }
    let home_manifest = complete(home)?;
    let program = Program::write(packages, home, home_manifest.as_ref(), config.rust.strict)?;
    if home_manifest.is_some() {
        lock(&cargo, home, &program.dir, config.rust.locked)?;
    }

    let triple = config.target_triple;
    let is_cross = triple != native_link::host_target_triple();
    if is_cross {
        cargo.add_target(triple)?;
    }
    let profile = match config.profile {
        NativeBuildProfile::Dev => "dev",
        NativeBuildProfile::Release => "release",
    };
    let command = || {
        let mut command = cargo.command(&program.dir);
        command
            .args(["rustc", "--lib", "--message-format=json-render-diagnostics"])
            .args(["--profile", profile, "--target", triple, "--target-dir"])
            .arg(home.join(RUST_DIR).join("target"))
            // The runtime catches Rust panics, and is linked with the result.
            .args(["--config", &format!("profile.{profile}.panic=\"unwind\"")])
            .args(["--config", &format!("profile.{profile}.lto=false")]);
        if is_cross {
            set_linker(&mut command, triple);
        }
        if output_kind == NativeOutputKind::SharedLibrary && native_link::is_linux(triple) {
            command.env("CARGO_ENCODED_RUSTFLAGS", "-Crelocation-model=pic");
        }
        command.args(["--", "--print=native-static-libs"]);
        command
    };
    let output = cargo.run(command, output::run_with_progress)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let hint = is_cross
            .then(|| cross_c_compiler_hint(triple, &stderr))
            .flatten()
            .map(|hint| format!("\n{hint}"))
            .unwrap_or_default();
        bail!("the Rust code does not compile\n\n{}{hint}", stderr.trim());
    }
    let compiled = Compiled::read(&output, &program.name)?;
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
    Ok(compiled.link)
}

/// Runs `cargo check` on the Rust that the users of `packages` wrote.
pub(crate) fn check(packages: &[RustPackage], options: RustOptions) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let cargo = Cargo::find(options)?;
    for home in homes(packages) {
        let in_home: Vec<&RustPackage> = packages.iter().filter(|p| p.home == home).collect();
        let ids = in_home
            .iter()
            .map(|package| package_id(package))
            .collect::<Result<Vec<_>>>()?;
        let command = || {
            let mut command = cargo.command(home);
            command.args(["check", "--quiet"]);
            if console::colors_enabled_stderr() {
                command.args(["--color", "always"]);
            }
            if options.locked {
                command.arg("--locked");
            }
            for (package, id) in in_home.iter().zip(&ids) {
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

// ── The program crate ────────────────────────────────────────────────────────

/// The crate that everything is packed into.
struct Program {
    dir: PathBuf,
    /// Has the id too, because Cargo puts the libraries of all programs in one
    /// folder and other programs may be built at the same time.
    name: String,
}

impl Program {
    /// Writes the crate for this combination of packages.
    fn write(
        packages: &[RustPackage],
        home: &Path,
        manifest: Option<&HomeManifest>,
        strict: bool,
    ) -> Result<Self> {
        check_names(packages)?;
        let connectors: Vec<PathBuf> = packages.iter().map(RustPackage::connectors).collect();
        let mut id = Sha256::new();
        for folder in &connectors {
            id.update(slashes(&relative(home, folder)));
            id.update([0]);
        }
        id.update([u8::from(strict)]);
        let id = hex::encode(&id.finalize()[..8]);
        let program = Self {
            dir: home.join(RUST_DIR).join("program").join(&id),
            name: format!("program_{id}"),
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
        };
        file.insert("dependencies".into(), dependencies.into());
        let profile = manifest.and_then(|manifest| manifest.table.get("profile"));
        let user_crates: Vec<&str> = packages.iter().map(|p| &*p.crate_name).collect();
        file.insert("profile".into(), profiles(profile, &user_crates)?.into());
        if let Some(patch) = manifest.and_then(|manifest| manifest.table.get("patch")) {
            file.insert("patch".into(), with_absolute_paths(patch, home));
        }
        let file = format!("# {DO_NOT_EDIT}\n{}", toml::to_string(&file)?);
        write(&program.dir.join(CARGO_TOML), &file)?;
        write(&program.dir.join("src").join(LIB_RS), &code)?;
        Ok(program)
    }
}

fn check_names(packages: &[RustPackage]) -> Result<()> {
    for (index, package) in packages.iter().enumerate() {
        let mut before = packages[..index].iter();
        if let Some(other) = before.find(|other| other.name == package.name) {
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

/// The user's profiles, where libraries have no debug info and no incremental
/// cache unless they say so. Both take a lot of disk space.
fn profiles(own: Option<&toml::Value>, user_crates: &[&str]) -> Result<toml::Table> {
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

/// Makes the program use the library versions of the project's `Cargo.lock`.
///
/// Cargo first adds what is missing to that file, as it would in a build.
fn lock(cargo: &Cargo, home: &Path, program: &Path, locked: bool) -> Result<()> {
    let command = || {
        let mut command = cargo.command(home);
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
            home.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    // Cargo adds the program's own crates to its copy, so what was copied is
    // remembered next to it.
    let versions = read(&home.join(CARGO_LOCK))?;
    let copied = program.join("copied.lock");
    if std::fs::read_to_string(&copied).ok().as_ref() != Some(&versions) {
        write(&program.join(CARGO_LOCK), &versions)?;
        write(&copied, &versions)?;
    }
    Ok(())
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
}
