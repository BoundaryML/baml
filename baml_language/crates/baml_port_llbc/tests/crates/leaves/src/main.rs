//! A crate whose dependency stays in Rust.

use engine::{Decoder, Encoding, Finder, Input, Needle, NARROW, WIDE};

#[derive(Clone, Debug)]
struct Label(&'static Encoding);

impl Label {
    fn new(label: &str) -> Result<Label, String> {
        match Encoding::for_label(label) {
            Some(e) => Ok(Label(e)),
            None => Err(format!("no encoding {label}")),
        }
    }
}

struct Reader {
    forced: Option<Label>,
    decoder: Option<Decoder>,
}

impl Reader {
    fn new(forced: Option<Label>) -> Reader {
        let decoder = forced.as_ref().map(|l| l.0.new_decoder());
        Reader { forced, decoder }
    }

    fn read(&mut self, bytes: &[u8]) -> String {
        let mut rest = bytes;
        if self.decoder.is_none() {
            let Some((found, skip)) = Encoding::for_bom(bytes) else {
                return "unknown".to_string();
            };
            if found == NARROW {
                return format!("plain {}", found.name());
            }
            rest = &bytes[skip..];
            self.decoder = Some(found.new_decoder());
        }
        let decoder = self.decoder.as_mut().unwrap();
        let units = decoder.decode(rest);
        format!("{units} of {}", decoder.encoding().name())
    }
}

fn lines(text: &str) -> Vec<&str> {
    let finder = Finder::new(b"\n;");
    let mut out = vec![];
    let mut at = 0;
    while let Some(end) = finder.find(&Input::new(text).from(at)) {
        out.push(&text[at..end]);
        at = end + 1;
    }
    out.push(&text[at..]);
    out
}

fn marks(bytes: &[u8]) -> (usize, Option<usize>, Vec<usize>) {
    let finder = Finder::new(b"!?");
    let mut tails = vec![];
    for (at, rest) in finder.find_iter(bytes) {
        tails.push(at + rest.len());
    }
    let mut found = finder.find_iter(bytes);
    let first = found.next().map(|(at, _)| at);
    (found.count(), first, tails)
}

fn first<B: AsRef<[u8]>>(bytes: B) -> (Option<u8>, usize) {
    let bytes = bytes.as_ref();
    match bytes.first() {
        Some(b) => (Some(*b), bytes.len()),
        None => (None, 0),
    }
}

#[derive(Debug)]
struct Failed(String);

impl Failed {
    fn new<E: std::error::Error>(e: E) -> Failed {
        Failed(e.to_string())
    }
}

fn check(pattern: &str) -> Result<usize, Failed> {
    engine::check(pattern).map_err(Failed::new)
}

/// Like ripgrep's `EncodingMode`: a union with a handle in it.
#[derive(Debug)]
enum Mode {
    Auto,
    Forced(Label),
    Off,
}

fn setup(name: &str) -> hot::Setup {
    let mode = match name {
        "auto" => Mode::Auto,
        "off" => Mode::Off,
        _ => Label::new(name).map_or(Mode::Off, Mode::Forced),
    };
    hot::Setup::new(mode)
}

fn describe(setup: &hot::Setup) -> String {
    match setup.mode {
        Mode::Auto => "auto".to_owned(),
        Mode::Forced(ref label) => format!("forced {}", label.0.name()),
        Mode::Off => "off".to_owned(),
    }
}

fn checked(setup: &hot::Setup) -> usize {
    #[cfg(debug_assertions)]
    {
        setup.checked + 1
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = setup;
        0
    }
}

mod hot {
    pub struct Setup {
        pub mode: super::Mode,
        opened: std::sync::atomic::AtomicUsize,
        /// Like clap's `ArgMatches::valid_args`: a field that only a build
        /// with debug assertions has, as the build that is ported does.
        #[cfg(debug_assertions)]
        pub checked: usize,
    }

    impl Setup {
        pub fn new(mode: super::Mode) -> Setup {
            let opened = Default::default();
            Setup {
                mode,
                opened,
                #[cfg(debug_assertions)]
                checked: 7,
            }
        }

        pub fn open(&self) -> usize {
            self.opened.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// Kept in Rust by its path.
    pub fn replace(bytes: &mut [u8], from: u8, to: u8) -> Option<usize> {
        let first = bytes.iter().position(|b| *b == from)?;
        for b in &mut bytes[first..] {
            if *b == from {
                *b = to;
            }
        }
        Some(first)
    }
}

struct Failure(String);

impl From<engine::BadWidth> for Failure {
    fn from(e: engine::BadWidth) -> Failure {
        Failure(format!("failed: {e}"))
    }
}

fn doubled(label: &str) -> Result<usize, Failure> {
    Ok(engine::width(label)? * 2)
}

/// `Width` has no path, so nothing outside `widest` can name it.
fn widest(of: &[u32]) -> u32 {
    struct Width(u32);
    let widths: Vec<Width> = of.iter().map(|w| Width(*w)).collect();
    engine::latest(widths).map_or(0, |w| w.0)
}

fn needles(of: &[&'static str]) -> usize {
    let needles: Vec<Needle> = of.iter().copied().map(Needle::new).collect();
    needles.iter().map(|n| first(n).1).sum()
}

fn main() {
    println!("{}", engine::help_len(Some("help")) + engine::help_len(None));
    println!("{} {}", engine::units::<u8>(8), engine::units::<u16>(8));
    println!("{}", engine::shown(3));
    println!("{}", needles(&["ab", "c"]));
    println!("{}", widest(&[3, 5]));
    println!("{:?} {}", check("(a)").ok(), check("a(b").unwrap_err().0);
    let mut bytes = b"a-b-c".to_vec();
    let at = hot::replace(&mut bytes[2..], b'-', b'+');
    println!("{at:?} {:?}", String::from_utf8_lossy(&bytes));
    println!("{:?} {:?} {:?}", first("ab"), first([7u8]), first(&Needle::new("xyz")));
    println!("{:?}", lines("a;bc\n;d"));
    println!("{:?} {:?}", marks(b"a!b?c!"), marks(b"none"));
    for name in ["auto", "narrow", "odd"] {
        let setup = setup(name);
        setup.open();
        println!("{} {} {}", describe(&setup), setup.open(), checked(&setup));
    }
    for label in ["wide", "narrow", "odd"] {
        match Label::new(label) {
            Ok(l) => {
                println!("{l:?} {}", l.0 == WIDE);
                let mut reader = Reader::new(Some(l.clone()));
                println!("{}", reader.read(b"abcd"));
                println!("{} {}", reader.read(b"ef"), reader.forced.is_some());
            }
            Err(e) => println!("{e}"),
        }
    }
    println!(
        "{} {} {}",
        Encoding::for_label("odd") == None,
        Encoding::for_label("wide") == Some(NARROW),
        Encoding::for_label("wide") != Some(WIDE),
    );
    let all = [WIDE, NARROW];
    println!("{} {}", all.contains(&NARROW), [WIDE].contains(&all[1]));
    println!("{} {}", all == [WIDE, NARROW], all[..] == [NARROW]);
    println!("{:?}", Encoding::for_bom(b"\xff\xfe"));
    for label in ["wide", "", "odd"] {
        match doubled(label) {
            Ok(n) => println!("{n}"),
            Err(e) => println!("{}", e.0),
        }
    }
    let mut reader = Reader::new(None);
    println!("{}", reader.read(b"none"));
    println!("{}", reader.read(b"\xefx"));
    println!("{}", reader.read(b"\xff\xfeabcd"));
}
