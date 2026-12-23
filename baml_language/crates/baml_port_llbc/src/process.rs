//! Child processes, as the classes of `support/process.baml`. The process
//! and its pipes are handles; what can wait for them is `async`, so that no
//! thread that runs BAML does.

use crate::cx::Support;
use crate::ir::Expr;
use crate::lower::Lower;
use crate::os::THROWN;
use crate::shim::Spec;
use crate::std_table::{is_support, peeled, result_tys, rstd, take};
use charon_lib::ast::Ty;

/// The class for a type of `std::process`.
pub(crate) fn class(key: &str) -> Option<&'static str> {
    Some(match key {
        "std::process::Command" => "Command",
        "std::process::Stdio" => "Stdio",
        "std::process::Child" => "Child",
        "std::process::ChildStdin" => "WritePipe",
        "std::process::ChildStdout" | "std::process::ChildStderr" => "ReadPipe",
        "std::process::ExitStatus" => "ExitStatus",
        "std::process::Output" => "Output",
        _ => return None,
    })
}

/// The name of the field `i` of a `std::process` type whose fields Charon
/// doesn't know.
pub(crate) fn field(key: &str, i: usize) -> Option<&'static str> {
    let names: &[&str] = match key {
        "std::process::Child" => &["process", "stdin", "stdout", "stderr"],
        "std::process::Output" => &["status", "stdout", "stderr"],
        _ => return None,
    };
    names.get(i).copied()
}

pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Expr> {
    let name = key.rsplit("::").next()?;
    if key == "Command::new" && is_support(l, dest, "Command") {
        return Some(rstd(l, "command", vec![], std::mem::take(args)));
    }
    if key.starts_with("Stdio::") && is_support(l, dest, "Stdio") {
        return Some(rstd(l, "stdio", vec![], vec![Expr::str(name)]));
    }
    if key.starts_with("From for Stdio::") && is_support(l, &tys[0], "File") {
        return Some(rstd(l, "stdio_file", vec![], std::mem::take(args)));
    }
    let of = |class: &str| {
        (key.starts_with(class) || key.contains(&format!(" for {class}::")))
            && tys.first().is_some_and(|t| is_support(l, peeled(t), class))
    };
    let method = |args: &mut Vec<Expr>, name: &str| {
        let rest = args.split_off(1);
        take(args, 0).method(name, rest)
    };
    if of("Command") {
        l.cx.need(Support::Process);
        return Some(match name {
            "arg" | "current_dir" | "stdin" | "stdout" | "stderr" => method(args, name),
            "args" => {
                if let Some((lazy, _)) = crate::iter::lazily(l, args[1].clone(), &tys[1]) {
                    args[1] = lazy.method("collect", vec![]);
                }
                method(args, "add_args")
            }
            "env" => method(args, "set_env"),
            "env_remove" => {
                args.push(Expr::null());
                method(args, "set_env")
            }
            "env_clear" => method(args, "clear_env"),
            "spawn" | "status" | "output" => {
                result_tys(l, dest);
                // `spawn` is a keyword.
                let name = if name == "spawn" { "launch" } else { name };
                method(args, name)
            }
            _ => return None,
        });
    }
    if of("Child") {
        return Some(match name {
            "wait" | "kill" | "wait_with_output" => {
                result_tys(l, dest);
                method(args, name)
            }
            "id" => {
                let process = take(args, 0).field("process");
                rstd(l, "os_child_id", vec![], vec![process])
            }
            _ => return None,
        });
    }
    if of("ExitStatus") {
        return Some(match name {
            "success" => method(args, name),
            "code" | "signal" => take(args, 0).field(name),
            _ => return None,
        });
    }
    None
}

/// The handles, with the Rust type of what each holds.
const HANDLES: [(&str, &str); 3] = [
    ("Process", "::std::process::Child"),
    (
        "ReadPipe",
        "::std::boxed::Box<dyn ::std::io::Read + ::core::marker::Send>",
    ),
    ("WritePipe", "::std::process::ChildStdin"),
];

/// Adds the bodies of `support/process.baml` to `spec`.
pub(crate) fn fill(spec: &mut Spec) {
    for (class, held) in HANDLES {
        let def = format!("pub struct {class}(pub crate::port_process::Shared<{held}>);");
        spec.types.insert(format!("rstd::{class}"), def);
    }
    let throwing = [
        (
            "os_spawn",
            "crate::port_process::command(&__p0, &__p1, __p2.as_deref(), &__p3, __p4, [(&__p5, __p6.as_deref()), (&__p7, __p8.as_deref()), (&__p9, __p10.as_deref())]).and_then(|mut c| c.spawn()).map(|c| ::std::sync::Arc::new(crate::port_handles::rstd::Process(crate::port_process::shared(c))))",
        ),
        (
            "os_wait",
            "crate::port_process::blocking(baml, &__p0.0, |c| c.wait()).await.map(crate::port_process::status)",
        ),
        (
            "os_kill",
            "crate::port_process::with(&__p0.0, |c| c.kill())",
        ),
        (
            "os_pipe_read",
            "crate::port_process::blocking(baml, &__p0.0, move |p| crate::port_os::read(p, __p1)).await",
        ),
        (
            "os_pipe_write",
            "{ let bytes = __p1.to_vec(); crate::port_process::blocking(baml, &__p0.0, move |p| ::std::io::Write::write(p, &bytes)).await }.map(|n| crate::port_bindings::BigInt::from_i128(n as i128))",
        ),
    ];
    let plain = [
        (
            "os_child_stdin",
            "crate::port_process::with(&__p0.0, |c| c.stdin.take()).map(|p| ::std::sync::Arc::new(crate::port_handles::rstd::WritePipe(crate::port_process::shared(p))))",
        ),
        (
            "os_child_stdout",
            "crate::port_process::with(&__p0.0, |c| c.stdout.take()).map(|p| ::std::sync::Arc::new(crate::port_handles::rstd::ReadPipe(crate::port_process::shared(::std::boxed::Box::new(p)))))",
        ),
        (
            "os_child_stderr",
            "crate::port_process::with(&__p0.0, |c| c.stderr.take()).map(|p| ::std::sync::Arc::new(crate::port_handles::rstd::ReadPipe(crate::port_process::shared(::std::boxed::Box::new(p)))))",
        ),
        (
            "os_child_id",
            "crate::port_bindings::BigInt::from_i128(crate::port_process::with(&__p0.0, |c| c.id()).into())",
        ),
        ("os_close_read", "crate::port_process::close(&__p0.0)"),
        ("os_close_write", "crate::port_process::close(&__p0.0)"),
    ];
    for (name, body) in plain {
        spec.functions.insert(format!("rstd.{name}"), body.into());
    }
    for (name, body) in throwing {
        let body = format!("let __r = {body};\n__r{THROWN}");
        spec.functions.insert(format!("rstd.{name}"), body);
    }
}

/// The prelude of a crate with those bodies.
pub(crate) const PRELUDE: &str = r#"
#[doc(hidden)]
pub mod port_process {
    use crate::port_bindings::BamlStr;
    use ::std::io;
    use ::std::process::{Command, ExitStatus, Stdio};
    use ::std::sync::{Arc, Mutex};

    pub type Shared<T> = Arc<Mutex<Option<T>>>;

    pub fn shared<T>(value: T) -> Shared<T> {
        Arc::new(Mutex::new(Some(value)))
    }

    pub fn close<T>(handle: &Shared<T>) {
        *handle.lock().expect("handle poisoned") = None;
    }

    pub fn with<T, R>(handle: &Shared<T>, f: impl FnOnce(&mut T) -> R) -> R {
        crate::port_os::with(handle, f)
    }

    /// [`with`] on a thread that may wait.
    pub fn blocking<T, R, F>(
        baml: &crate::port_bindings::AsyncBaml<'_>,
        handle: &Shared<T>,
        f: F,
    ) -> impl Future<Output = R> + use<T, R, F>
    where
        T: Send + 'static,
        R: Send + 'static,
        F: FnOnce(&mut T) -> R + Send + 'static,
    {
        let handle = Arc::clone(handle);
        baml.spawn_blocking(move || with(&handle, f))
    }

    fn stdio((kind, file): (&str, Option<&crate::port_handles::rstd::File>)) -> io::Result<Stdio> {
        Ok(match kind {
            "null" => Stdio::null(),
            "piped" => Stdio::piped(),
            "file" => {
                let file = file.expect("a file to redirect to");
                crate::port_os::with(&file.0, |f| f.try_clone())?.into()
            }
            _ => Stdio::inherit(),
        })
    }

    pub fn command(
        program: &str,
        args: &[BamlStr],
        dir: Option<&str>,
        env: &[(BamlStr, Option<BamlStr>)],
        clear: bool,
        [stdin, stdout, stderr]: [(&str, Option<&crate::port_handles::rstd::File>); 3],
    ) -> io::Result<Command> {
        let mut command = Command::new(program);
        command
            .args(args.iter().map(BamlStr::as_str))
            .stdin(stdio(stdin)?)
            .stdout(stdio(stdout)?)
            .stderr(stdio(stderr)?);
        if let Some(dir) = dir {
            command.current_dir(dir);
        }
        if clear {
            command.env_clear();
        }
        for (name, value) in env {
            match value {
                Some(value) => command.env(name.as_str(), value.as_str()),
                None => command.env_remove(name.as_str()),
            };
        }
        Ok(command)
    }

    pub fn status(s: ExitStatus) -> crate::port_bindings::root::rstd::ExitStatus {
        #[cfg(unix)]
        let signal = ::std::os::unix::process::ExitStatusExt::signal(&s);
        #[cfg(not(unix))]
        let signal: Option<i32> = None;
        crate::port_bindings::root::rstd::ExitStatus {
            code: s.code().map(Into::into),
            signal: signal.map(Into::into),
            text: s.to_string().into(),
            debug: format!("{s:?}").into(),
        }
    }
}
"#;
