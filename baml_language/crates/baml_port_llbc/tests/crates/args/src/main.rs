//! Command-line arguments read with `lexopt`, as ripgrep does.

use anyhow::Context;
use std::ffi::OsString;

#[derive(Debug, Default)]
struct Low {
    quiet: bool,
    threads: Option<u64>,
    positional: Vec<OsString>,
}

struct Parser {
    strict: bool,
}

impl Parser {
    fn parse<I, O>(&self, rawargs: I, args: &mut Low) -> anyhow::Result<()>
    where
        I: IntoIterator<Item = O>,
        O: Into<OsString>,
    {
        let mut p = lexopt::Parser::from_args(rawargs);
        while let Some(arg) = p.next().context("invalid CLI arguments")? {
            match arg {
                lexopt::Arg::Value(value) => args.positional.push(value),
                lexopt::Arg::Short('q') => args.quiet = true,
                lexopt::Arg::Long(name) if name == "threads" => {
                    let v = p
                        .value()
                        .with_context(|| format!("missing value for {}", "--threads"))?;
                    let s = v.into_string().map_err(|_| anyhow::anyhow!("not utf8"))?;
                    args.threads = Some(s.parse()?);
                }
                lexopt::Arg::Short(_) if !self.strict => {}
                lexopt::Arg::Short(ch) => return Err(anyhow::anyhow!("unrecognized flag -{ch}")),
                lexopt::Arg::Long(name) => {
                    return Err(anyhow::anyhow!("unrecognized flag --{name}"));
                }
            }
        }
        Ok(())
    }
}

fn run(strict: bool, raw: Vec<OsString>) {
    let mut low = Low::default();
    let r = Parser { strict }.parse(raw, &mut low);
    println!("{low:?}");
    if let Err(e) = r {
        println!("{e:#}");
    }
}

fn main() {
    let mut low = Low::default();
    Parser { strict: true }
        .parse(std::env::args_os().skip(1), &mut low)
        .unwrap();
    println!("{low:?}");
    run(
        true,
        vec![
            "-q".into(),
            "x".into(),
            "--threads=4".into(),
            "--".into(),
            "-z".into(),
        ],
    );
    run(true, vec!["-qz".into()]);
    run(false, vec!["-qz".into(), "--threads".into()]);
    run(false, vec!["--threads".into(), "four".into()]);
    run(true, vec!["--what".into()]);
}
