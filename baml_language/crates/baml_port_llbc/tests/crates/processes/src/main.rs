use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::thread::JoinHandle;

/// The output of a command, with what it says on stderr kept for `close`, as
/// `grep_cli` reads one.
struct Reader {
    child: Child,
    stderr: Stderr,
    eof: bool,
}

enum Stderr {
    Async(Option<JoinHandle<String>>),
    Sync(ChildStderr),
}

fn text(stderr: &mut ChildStderr) -> String {
    let mut bytes = vec![];
    match stderr.read_to_end(&mut bytes) {
        Ok(_) => String::from_utf8_lossy(&bytes).trim().to_string(),
        Err(e) => e.to_string(),
    }
}

impl Reader {
    fn new(command: &mut Command, wait: bool) -> io::Result<Reader> {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stderr = child.stderr.take().unwrap();
        let stderr = if wait {
            Stderr::Sync(stderr)
        } else {
            Stderr::Async(Some(std::thread::spawn(move || text(&mut stderr))))
        };
        Ok(Reader {
            child,
            stderr,
            eof: false,
        })
    }

    fn close(&mut self) -> io::Result<()> {
        let stdout = match self.child.stdout.take() {
            None => return Ok(()),
            Some(stdout) => stdout,
        };
        drop(stdout);
        let status = self.child.wait()?;
        if status.success() {
            return Ok(());
        }
        let said = match &mut self.stderr {
            Stderr::Async(thread) => thread.take().unwrap().join().unwrap(),
            Stderr::Sync(stderr) => text(stderr),
        };
        if !self.eof && said.is_empty() {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::Other,
            format!("{status} {:?}: {said}", status.code()),
        ))
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            println!("dropped: {e}");
        }
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let stdout = match self.child.stdout {
            None => return Ok(0),
            Some(ref mut stdout) => stdout,
        };
        let n = stdout.read(buf)?;
        if n == 0 {
            self.eof = true;
            self.close().map(|_| 0)
        } else {
            Ok(n)
        }
    }
}

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.arg("-c").arg(script);
    command
}

fn reads(script: &str, wait: bool) {
    let mut command = shell(script);
    let all = Reader::new(&mut command, wait).and_then(io::read_to_string);
    println!("{command:?} gives {all:?}");
}

/// Stops reading before the command is done, which a full pipe would keep
/// from ending were the pipe not closed.
fn stops_early() -> io::Result<()> {
    let mut reader = Reader::new(&mut shell("yes"), false)?;
    let mut two = [0u8; 2];
    reader.read_exact(&mut two)?;
    println!("{two:?}");
    reader.close()
}

fn from_file(path: &Path) -> io::Result<String> {
    let mut command = Command::new("cat");
    command.args(["-", "/dev/null"]);
    command.stdin(Stdio::from(File::open(path)?));
    io::read_to_string(Reader::new(&mut command, true)?)
}

fn through_pipes() -> io::Result<()> {
    let mut child = Command::new("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"one\ntwo\n")?;
    stdin.flush()?;
    drop(stdin);
    let mut out = vec![];
    child.stdout.as_mut().unwrap().read_to_end(&mut out)?;
    println!("{:?} {}", String::from_utf8_lossy(&out), child.wait()?);
    Ok(())
}

fn at_once() -> io::Result<()> {
    let out = shell("echo out; echo err >&2; exit 3").output()?;
    println!(
        "{} {:?} {:?}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let status = shell("test \"$NAME\" = value && test \"$PWD\" = /")
        .env("NAME", "value")
        .current_dir("/")
        .status()?;
    println!("{status} {}", status.success());
    println!("{}", shell("kill -9 $$").stdin(Stdio::null()).status()?);
    let mut child = shell("sleep 60").spawn()?;
    child.kill()?;
    println!("{:?}", child.wait()?.code());
    Ok(())
}

/// A command for compressed names only.
fn found(name: &str) -> Option<Command> {
    name.ends_with(".gz").then(|| shell("true"))
}

/// Drops each `Option<Command>` on paths where its variant is known.
fn finds() {
    for name in ["a.gz", "b.gz"] {
        assert!(found(name).is_some(), "no command for {name}");
    }
    for name in ["a.txt", "b"] {
        assert!(found(name).is_none());
    }
    assert!(found("c").is_none());
    println!("finds");
}

fn main() {
    finds();
    reads("echo hello; echo there", true);
    reads("echo some; echo 'went \"wrong\"' >&2; exit 2", true);
    reads("echo some; echo wrong >&2; exit 2", false);
    reads("head -c 300000 /dev/zero >&2", false);
    println!("{:?}", stops_early());
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    println!("{:?}", from_file(&here.join("Cargo.toml")));
    println!("{:?}", through_pipes());
    println!("{:?}", at_once());
    let missing = Command::new("no-such-program").spawn();
    println!("{:?}", missing.map(|_| ()).map_err(|e| (e.kind(), e.to_string())));
    for script in ["exit 1", "echo no >&2; exit 1"] {
        if let Ok(reader) = Reader::new(&mut shell(script), true) {
            println!("made {}", reader.eof);
        }
    }
}
