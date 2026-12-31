//! Chooses the linker of a native build, and what `baml-lld` is told for each
//! object format.
//!
//! A program without user Rust links with the toolchain's own `baml-lld` and
//! `lib/<target>/sysroot/`, on every host and for every target, so it needs
//! nothing else installed. The stub libraries in a sysroot name only what the
//! archives beside them import, so projects with user Rust, and host builds with
//! archives from elsewhere, keep the linkers that they had before.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

use super::{
    BAML_CC_ENV, BAML_LLD_ENV, BAML_SYSROOT_ENV, ExtraLinkInputs, NativeOutputKind, ToolchainEnv,
    build_lld_linux_args, darwin_arch_flag, installed_toolchain_root, is_apple_darwin, is_linux,
    is_linux_musl, is_windows_msvc, resolve_baml_lld_in, resolve_sysroot_in, rust_lld_env,
};

/// The oldest macOS that the Rust in our archives supports.
const MACOS_MIN_ARM64: &str = "11.0";
const MACOS_MIN_X86_64: &str = "10.12";
/// The macOS whose behavior a program asks for where it differs by SDK version.
const MACOS_SDK: &str = "15.5";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Linker {
    /// `BAML_CC`, or the C compiler or Visual Studio linker of this machine.
    System,
    Lld {
        lld: PathBuf,
        sysroot: PathBuf,
    },
}

/// What the choice of a linker depends on.
pub(super) struct Choice<'a> {
    pub env: ToolchainEnv,
    pub baml_cc: Option<&'a OsStr>,
    pub baml_lld: Option<&'a OsStr>,
    pub baml_sysroot: Option<&'a OsStr>,
    pub has_user_rust: bool,
    pub runtime_lib: &'a Path,
    pub std_libs: &'a [PathBuf],
    pub target: &'a str,
    pub output_kind: NativeOutputKind,
}

impl Choice<'_> {
    pub(super) fn linker(&self) -> Result<Linker> {
        if self.baml_cc.is_some() || self.uses_system_linker() {
            return Ok(Linker::System);
        }
        Ok(Linker::Lld {
            lld: self.lld()?,
            sysroot: self.sysroot()?,
        })
    }

    fn uses_system_linker(&self) -> bool {
        let is_host = self.target == self.env.host_triple;
        if self.has_user_rust {
            if !is_linux(self.target) {
                return true;
            }
            let stubs_only = !is_linux_musl(self.target) && self.baml_sysroot.is_none();
            return is_host
                && self.baml_lld.is_none()
                && (self.output_kind == NativeOutputKind::Executable
                    || stubs_only
                    || self.sysroot().is_err());
        }
        // A source checkout has neither `baml-lld` nor a sysroot until
        // `scripts/baml-native-toolchain` stages them.
        let has_system_linker =
            is_host || (is_apple_darwin(self.target) && is_apple_darwin(&self.env.host_triple));
        let is_staged = self
            .runtime_lib
            .parent()
            .is_some_and(|dir| dir.join("sysroot").is_dir())
            && self.toolchain_lld().is_some();
        has_system_linker
            && self.baml_lld.is_none()
            && self.baml_sysroot.is_none()
            && (self.has_archive_from_elsewhere()
                || (!is_staged && installed_toolchain_root(&self.env).is_none()))
    }

    /// Whether an archive is not one of those that the stub libraries were made
    /// from. A musl sysroot has the whole libc, so it serves any archive.
    fn has_archive_from_elsewhere(&self) -> bool {
        if is_linux_musl(self.target) {
            return false;
        }
        let Ok(sysroot) = self.sysroot() else {
            return false;
        };
        let real = |dir: &Path| dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let own_dir = sysroot.parent().map(real);
        std::iter::once(self.runtime_lib)
            .chain(self.std_libs.iter().map(PathBuf::as_path))
            .any(|archive| archive.parent().map(real) != own_dir)
    }

    fn toolchain_lld(&self) -> Option<PathBuf> {
        let name = format!("baml-lld{}", std::env::consts::EXE_SUFFIX);
        self.env
            .toolchain_roots()
            .into_iter()
            .map(|(_, root)| root.join("bin").join(&name))
            .find(|lld| lld.is_file())
    }

    fn lld(&self) -> Result<PathBuf> {
        if self.baml_lld.is_some() {
            return resolve_baml_lld_in(&self.env, self.baml_lld);
        }
        if self.has_user_rust {
            return resolve_baml_lld_in(&rust_lld_env(self.env.clone()), None);
        }
        if let Some(lld) = self.toolchain_lld() {
            return Ok(lld);
        }
        if let Some(root) = installed_toolchain_root(&self.env) {
            anyhow::bail!(
                "the BAML toolchain in `{}` is incomplete: it has no linker \
                 (`bin/baml-lld{}`).\n{}",
                root.display(),
                std::env::consts::EXE_SUFFIX,
                reinstall_hint(&format!("`{BAML_LLD_ENV}` to an LLVM linker"))
            );
        }
        resolve_baml_lld_in(&rust_lld_env(self.env.clone()), None)
    }

    fn sysroot(&self) -> Result<PathBuf> {
        let find = |env: &ToolchainEnv| {
            resolve_sysroot_in(
                env,
                self.baml_sysroot,
                self.runtime_lib.parent(),
                self.target,
            )
        };
        let installed = installed_toolchain_root(&self.env);
        let found = find(&self.env);
        if found.is_ok() || self.baml_sysroot.is_some() {
            return found;
        }
        match installed {
            Some(root) if !self.has_user_rust => anyhow::bail!(
                "the BAML toolchain in `{}` is incomplete: it has no `lib/{}/sysroot`, the \
                 libraries that programs for this target link with.\n{}",
                root.display(),
                self.target,
                reinstall_hint(&format!("`{BAML_SYSROOT_ENV}` to a sysroot of the target"))
            ),
            _ if is_linux_musl(self.target) => find(&self.env.clone().with_rustc_sysroot()),
            _ => found,
        }
    }
}

fn reinstall_hint(variable: &str) -> String {
    format!(
        "Repair it with `baml toolchain install {} --force`, or set {variable}, or \
         `{BAML_CC_ENV}` to a linker for the target.",
        baml_version::CANONICAL_VERSION
    )
}

/// The files and settings of one link.
pub(super) struct Link<'a> {
    pub target: &'a str,
    pub output_kind: NativeOutputKind,
    pub sysroot: &'a Path,
    /// What a shared library calls itself.
    pub soname: &'a OsStr,
    pub object: &'a Path,
    pub extra_objects: &'a [PathBuf],
    pub extra_archives: &'a [PathBuf],
    pub std_libs: &'a [PathBuf],
    pub runtime_lib: &'a Path,
    pub extras: &'a ExtraLinkInputs,
    pub release_mode: bool,
    /// The only symbols to export, and the file that lists them for the linker.
    pub exports: Option<(&'a [&'a str], &'a Path)>,
    pub output: &'a Path,
}

impl Link<'_> {
    pub(super) fn args(&self, lld: &Path) -> Result<Vec<OsString>> {
        if is_apple_darwin(self.target) {
            self.macho_args(lld)
        } else if is_windows_msvc(self.target) {
            self.coff_args(lld)
        } else {
            self.elf_args(lld)
        }
    }

    /// What the exports file holds, in the form of the target's linker.
    pub(super) fn exports_file(target: &str, exports: &[&str]) -> String {
        if is_apple_darwin(target) {
            exports.iter().map(|name| format!("_{name}\n")).collect()
        } else {
            let globals: String = exports.iter().map(|name| format!("{name}; ")).collect();
            format!("{{ global: {globals}local: *; }};\n")
        }
    }

    fn inputs(&self) -> impl Iterator<Item = OsString> {
        std::iter::once(self.object)
            .chain(self.extra_objects.iter().map(PathBuf::as_path))
            .chain(self.extra_archives.iter().map(PathBuf::as_path))
            .chain(self.std_libs.iter().map(PathBuf::as_path))
            .chain([self.runtime_lib])
            .map(|path| path.as_os_str().to_os_string())
    }

    fn elf_args(&self, lld: &Path) -> Result<Vec<OsString>> {
        build_lld_linux_args(
            lld,
            self.target,
            self.output_kind,
            self.sysroot,
            self.soname,
            self.object,
            self.extra_objects,
            self.extra_archives,
            self.std_libs,
            self.runtime_lib,
            self.extras,
            self.output,
            self.release_mode,
            self.exports,
        )
    }

    fn macho_args(&self, lld: &Path) -> Result<Vec<OsString>> {
        let Some(arch) = darwin_arch_flag(self.target) else {
            anyhow::bail!("unsupported macOS architecture in target `{}`", self.target);
        };
        let min_version = if arch == "arm64" {
            MACOS_MIN_ARM64
        } else {
            MACOS_MIN_X86_64
        };
        let mut args = flavor(lld, "darwin", "ld64.lld");
        args.extend(["-arch", arch, "-platform_version", "macos"].map(OsString::from));
        args.extend([min_version, MACOS_SDK, "-syslibroot"].map(OsString::from));
        // lld adds `/usr/lib` to it, and Windows takes no `/` after `\\?\`.
        args.push(dunce::simplified(self.sysroot).into());
        // `-w`: some C objects in our archives were compiled for a newer macOS,
        // which is a warning for each of them.
        args.extend(["-dead_strip", "-dead_strip_dylibs", "-w"].map(OsString::from));
        if self.output_kind == NativeOutputKind::SharedLibrary {
            args.extend(["-dylib", "-install_name"].map(OsString::from));
            let mut install_name = OsString::from("@rpath/");
            install_name.push(self.soname);
            args.push(install_name);
        }
        if let Some((exports, file)) = self.exports {
            for name in exports {
                args.extend([OsString::from("-u"), format!("_{name}").into()]);
            }
            args.extend([OsString::from("-exported_symbols_list"), file.into()]);
        }
        args.extend(self.inputs());
        // `-dead_strip_dylibs` drops those that the program does not use.
        args.extend(
            [
                "-lSystem",
                "-framework",
                "Security",
                "-framework",
                "CoreFoundation",
            ]
            .map(OsString::from),
        );
        args.extend([OsString::from("-o"), self.output.into()]);
        Ok(args)
    }

    fn coff_args(&self, lld: &Path) -> Result<Vec<OsString>> {
        let machine = if self.target.starts_with("aarch64-") {
            "/MACHINE:ARM64"
        } else {
            "/MACHINE:X64"
        };
        let mut args = flavor(lld, "link", "lld-link");
        // Our archives name Visual C++'s libraries, which the sysroot replaces.
        // They also export symbols, for which a program would get a `.lib` file.
        args.extend(
            ["/NOLOGO", machine, "/NODEFAULTLIB", "/NOIMPLIB", "/OPT:REF"].map(OsString::from),
        );
        args.push(match self.output_kind {
            NativeOutputKind::SharedLibrary => "/DLL".into(),
            NativeOutputKind::Executable => "/SUBSYSTEM:CONSOLE".into(),
        });
        let mut output = OsString::from("/OUT:");
        output.push(self.output);
        args.push(output);
        for name in self.exports.map_or(&[][..], |(exports, _)| exports) {
            args.push(format!("/INCLUDE:{name}").into());
            args.push(format!("/EXPORT:{name}").into());
        }
        args.extend(self.inputs());
        let mut libs: Vec<PathBuf> = std::fs::read_dir(self.sysroot)
            .with_context(|| format!("cannot read `{}`", self.sysroot.display()))?
            .map(|entry| Ok(entry?.path()))
            .collect::<std::io::Result<_>>()?;
        libs.retain(|path| path.extension().is_some_and(|kind| kind == "lib"));
        if libs.is_empty() {
            anyhow::bail!(
                "sysroot `{}` has no `.lib` files for `{}`",
                self.sysroot.display(),
                self.target
            );
        }
        libs.sort();
        args.extend(libs.into_iter().map(PathBuf::into_os_string));
        Ok(args)
    }
}

/// Tells one LLVM linker program which linker to be, unless its name says so.
fn flavor(lld: &Path, flavor: &str, own_name: &str) -> Vec<OsString> {
    let is_named = lld
        .file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case(own_name))
        || lld.file_name().is_some_and(|name| name == own_name);
    if is_named {
        Vec::new()
    } else {
        ["-flavor", flavor].map(OsString::from).into()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const LINUX: &str = "x86_64-unknown-linux-gnu";
    const MAC: &str = "aarch64-apple-darwin";
    const WINDOWS: &str = "x86_64-pc-windows-msvc";

    /// A toolchain directory whose CLI runs on `host`.
    struct Toolchain {
        dir: tempfile::TempDir,
        host: &'static str,
        runtime_lib: PathBuf,
    }

    impl Toolchain {
        fn new(host: &'static str, target: &str, files: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let lib_dir = dir.path().join("lib").join(target);
            fs::create_dir_all(&lib_dir).unwrap();
            for file in files {
                let path = dir.path().join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, baml_version::CANONICAL_VERSION).unwrap();
            }
            Self {
                runtime_lib: lib_dir.join("libbex2_runtime.a"),
                dir,
                host,
            }
        }

        fn lld(&self) -> PathBuf {
            self.dir.path().join(lld_file())
        }

        fn choice<'a>(&'a self, target: &'a str) -> Choice<'a> {
            Choice {
                env: ToolchainEnv {
                    exe_dir: Some(self.dir.path().join("bin")),
                    host_triple: self.host.to_string(),
                    ..ToolchainEnv::default()
                },
                baml_cc: None,
                baml_lld: None,
                baml_sysroot: None,
                has_user_rust: false,
                runtime_lib: &self.runtime_lib,
                std_libs: &[],
                target,
                output_kind: NativeOutputKind::Executable,
            }
        }
    }

    fn lld_file() -> String {
        format!("bin/baml-lld{}", std::env::consts::EXE_SUFFIX)
    }

    #[test]
    fn pure_programs_link_with_the_toolchain_for_every_target() {
        for host in [LINUX, MAC, WINDOWS] {
            for target in [
                LINUX,
                MAC,
                WINDOWS,
                "aarch64-unknown-linux-gnu",
                "x86_64-apple-darwin",
                "aarch64-pc-windows-msvc",
                "x86_64-unknown-linux-musl",
                "aarch64-unknown-linux-musl",
            ] {
                let sysroot = format!("lib/{target}/sysroot/stub");
                let toolchain = Toolchain::new(host, target, &["VERSION", &lld_file(), &sysroot]);
                assert_eq!(
                    toolchain.choice(target).linker().unwrap(),
                    Linker::Lld {
                        lld: toolchain.lld(),
                        sysroot: toolchain.runtime_lib.with_file_name("sysroot"),
                    },
                    "{host} to {target}"
                );
            }
        }
    }

    #[test]
    fn an_incomplete_toolchain_says_what_it_lacks() {
        for host in [LINUX, WINDOWS] {
            let toolchain =
                Toolchain::new(host, LINUX, &["VERSION", &format!("lib/{LINUX}/sysroot/a")]);
            let error = toolchain.choice(LINUX).linker().unwrap_err().to_string();
            assert!(error.contains("no linker (`bin/baml-lld"), "{error}");
            assert!(error.contains("--force"), "{error}");
            assert!(error.contains("BAML_LLD"), "{error}");

            let toolchain = Toolchain::new(host, MAC, &["VERSION", &lld_file()]);
            let error = toolchain.choice(MAC).linker().unwrap_err().to_string();
            assert!(
                error.contains(&format!("no `lib/{MAC}/sysroot`")),
                "{error}"
            );
            assert!(error.contains("BAML_SYSROOT"), "{error}");
        }
    }

    #[test]
    fn a_checkout_uses_the_system_linker_until_the_toolchain_is_staged() {
        let toolchain = Toolchain::new(LINUX, LINUX, &[]);
        assert_eq!(toolchain.choice(LINUX).linker().unwrap(), Linker::System);
        // Another linker does not make up for a missing sysroot.
        assert!(toolchain.choice(WINDOWS).linker().is_err());

        let staged = Toolchain::new(
            LINUX,
            LINUX,
            &[&lld_file(), &format!("lib/{LINUX}/sysroot/a")],
        );
        assert!(matches!(
            staged.choice(LINUX).linker().unwrap(),
            Linker::Lld { .. }
        ));
    }

    #[test]
    fn environment_variables_override_the_toolchain() {
        let sysroot = format!("lib/{LINUX}/sysroot/a");
        let toolchain = Toolchain::new(
            LINUX,
            LINUX,
            &[
                "VERSION",
                &lld_file(),
                &sysroot,
                "my/ld.lld",
                "my/sysroot/a",
            ],
        );
        let my_lld = toolchain.dir.path().join("my/ld.lld");
        let my_sysroot = toolchain.dir.path().join("my/sysroot");
        let choice = Choice {
            baml_lld: Some(my_lld.as_os_str()),
            baml_sysroot: Some(my_sysroot.as_os_str()),
            ..toolchain.choice(LINUX)
        };
        assert_eq!(
            choice.linker().unwrap(),
            Linker::Lld {
                lld: my_lld.clone(),
                sysroot: my_sysroot.clone(),
            }
        );
        let choice = Choice {
            baml_cc: Some(OsStr::new("clang")),
            ..choice
        };
        assert_eq!(choice.linker().unwrap(), Linker::System);
    }

    #[test]
    fn archives_from_elsewhere_keep_the_system_linker_of_the_host() {
        for (host, target) in [
            (LINUX, LINUX),
            (WINDOWS, WINDOWS),
            (MAC, MAC),
            (MAC, "x86_64-apple-darwin"),
        ] {
            let sysroot = format!("lib/{target}/sysroot/a");
            let toolchain = Toolchain::new(host, target, &["VERSION", &lld_file(), &sysroot]);
            let elsewhere = tempfile::tempdir().unwrap();
            let other = elsewhere.path().join("libbex2_boundary.a");
            let own = [toolchain.runtime_lib.with_file_name("libstd_fs.a")];
            let choice = || Choice {
                std_libs: &own,
                ..toolchain.choice(target)
            };
            assert!(matches!(choice().linker().unwrap(), Linker::Lld { .. }));
            let with_runtime = Choice {
                runtime_lib: &other,
                ..choice()
            };
            assert_eq!(with_runtime.linker().unwrap(), Linker::System, "{target}");
            let others = [own[0].clone(), other.clone()];
            let with_std = Choice {
                std_libs: &others,
                ..choice()
            };
            assert_eq!(with_std.linker().unwrap(), Linker::System, "{target}");
            let lld = toolchain.lld();
            let with_lld = Choice {
                runtime_lib: &other,
                baml_lld: Some(lld.as_os_str()),
                ..choice()
            };
            assert!(matches!(with_lld.linker().unwrap(), Linker::Lld { .. }));
        }

        // There is no system linker for another system, and musl is not a stub.
        let musl = "x86_64-unknown-linux-musl";
        for (host, target) in [(LINUX, MAC), (LINUX, WINDOWS), (musl, musl)] {
            let sysroot = format!("lib/{target}/sysroot/a");
            let toolchain = Toolchain::new(host, target, &["VERSION", &lld_file(), &sysroot]);
            let choice = Choice {
                runtime_lib: Path::new("/elsewhere/libbex2_boundary.a"),
                ..toolchain.choice(target)
            };
            assert!(matches!(choice.linker().unwrap(), Linker::Lld { .. }));
        }
    }

    #[test]
    fn user_rust_keeps_the_system_linker_of_the_host() {
        for (host, kind) in [
            (LINUX, NativeOutputKind::Executable),
            (LINUX, NativeOutputKind::SharedLibrary),
            (MAC, NativeOutputKind::Executable),
            (WINDOWS, NativeOutputKind::Executable),
        ] {
            let sysroot = format!("lib/{host}/sysroot/a");
            let toolchain = Toolchain::new(host, host, &["VERSION", &lld_file(), &sysroot]);
            let choice = Choice {
                has_user_rust: true,
                output_kind: kind,
                ..toolchain.choice(host)
            };
            assert_eq!(choice.linker().unwrap(), Linker::System, "{host} {kind:?}");
        }
    }

    fn args(target: &str, output_kind: NativeOutputKind, lld: &str) -> Vec<String> {
        args_with(Path::new("sysroot"), target, output_kind, lld)
    }

    fn args_with(
        sysroot: &Path,
        target: &str,
        output_kind: NativeOutputKind,
        lld: &str,
    ) -> Vec<String> {
        let std_libs = [PathBuf::from("std_fs")];
        let exports = ["baml_lib_init"];
        Link {
            target,
            output_kind,
            sysroot,
            soname: OsStr::new("libshop.dylib"),
            object: Path::new("module.o"),
            extra_objects: &[],
            extra_archives: &[],
            std_libs: &std_libs,
            runtime_lib: Path::new("runtime"),
            extras: &ExtraLinkInputs::default(),
            release_mode: true,
            exports: (output_kind == NativeOutputKind::SharedLibrary)
                .then_some((&exports[..], Path::new("exports"))),
            output: Path::new("out"),
        }
        .args(Path::new(lld))
        .unwrap()
        .into_iter()
        .map(|arg| arg.into_string().unwrap())
        .collect()
    }

    #[test]
    fn mach_o_arguments() {
        assert_eq!(
            args(MAC, NativeOutputKind::Executable, "baml-lld").join(" "),
            "-flavor darwin -arch arm64 -platform_version macos 11.0 15.5 -syslibroot sysroot \
             -dead_strip -dead_strip_dylibs -w module.o std_fs runtime -lSystem \
             -framework Security -framework CoreFoundation -o out"
        );
        let shared = args(
            "x86_64-apple-darwin",
            NativeOutputKind::SharedLibrary,
            "ld64.lld",
        )
        .join(" ");
        assert!(
            shared.starts_with("-arch x86_64 -platform_version macos 10.12 "),
            "{shared}"
        );
        assert!(
            shared.contains(
                "-dylib -install_name @rpath/libshop.dylib -u _baml_lib_init \
                 -exported_symbols_list exports"
            ),
            "{shared}"
        );
        assert_eq!(Link::exports_file(MAC, &["a", "b"]), "_a\n_b\n");
    }

    #[cfg(windows)]
    #[test]
    fn mach_o_sysroot_is_an_ordinary_windows_path() {
        let sysroot = Path::new(r"\\?\C:\baml\lib\aarch64-apple-darwin\sysroot");
        let args = args_with(sysroot, MAC, NativeOutputKind::Executable, "baml-lld").join(" ");
        assert!(
            args.contains(r"-syslibroot C:\baml\lib\aarch64-apple-darwin\sysroot "),
            "{args}"
        );
    }

    #[test]
    fn elf_shared_library_arguments() {
        let shared = args(LINUX, NativeOutputKind::SharedLibrary, "baml-lld").join(" ");
        assert!(shared.starts_with("-flavor gnu "), "{shared}");
        assert!(
            shared.contains("--undefined=baml_lib_init --version-script=exports"),
            "{shared}"
        );
        assert_eq!(
            Link::exports_file(LINUX, &["a", "b"]),
            "{ global: a; b; local: *; };\n"
        );
    }

    #[test]
    fn coff_arguments() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["kernel32.lib", "baml_crt.lib", "PROVENANCE.txt"] {
            fs::write(dir.path().join(file), "stub").unwrap();
        }
        let sysroot = dir.path().display();
        let exe = args_with(
            dir.path(),
            WINDOWS,
            NativeOutputKind::Executable,
            "baml-lld.exe",
        );
        let separator = std::path::MAIN_SEPARATOR;
        assert_eq!(
            exe.join(" "),
            format!(
                "-flavor link /NOLOGO /MACHINE:X64 /NODEFAULTLIB /NOIMPLIB /OPT:REF \
                 /SUBSYSTEM:CONSOLE /OUT:out module.o std_fs runtime \
                 {sysroot}{separator}baml_crt.lib {sysroot}{separator}kernel32.lib"
            )
        );
        let dll = args_with(
            dir.path(),
            "aarch64-pc-windows-msvc",
            NativeOutputKind::SharedLibrary,
            "lld-link.exe",
        )
        .join(" ");
        assert!(dll.starts_with("/NOLOGO /MACHINE:ARM64 "), "{dll}");
        assert!(
            dll.contains(" /DLL /OUT:out /INCLUDE:baml_lib_init /EXPORT:baml_lib_init "),
            "{dll}"
        );
    }
}
