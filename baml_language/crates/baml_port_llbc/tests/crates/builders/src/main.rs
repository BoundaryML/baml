use args::{Args, CommandFactory, Described, Parser, PossibleValue, Resettable, ValueEnum};
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR};

#[derive(Clone, Copy, Debug)]
enum FileType {
    File,
    Directory,
}

impl FileType {
    fn to_possible_value(self) -> PossibleValue {
        match self {
            FileType::File => PossibleValue::new("file").alias("f"),
            FileType::Directory => PossibleValue::new("directory").alias("d").alias("dir"),
        }
    }
}

impl CommandFactory for FileType {
    fn command() -> String {
        "find".to_string()
    }
}

/// Only Rust calls it, and no other use of `alias` is given a `char`.
impl ValueEnum for FileType {
    fn described(&self) -> Option<PossibleValue> {
        Some(
            PossibleValue::new("described")
                .alias(Resettable::Reset)
                .alias('d'),
        )
    }
}

/// Two impls with a function each that has no `self`, kept in Rust.
impl Args<u8> for FileType {
    fn augment(usage: String, extra: u8) -> String {
        let bytes = [extra];
        let at = bytes.as_ptr();
        format!("{usage} {}", unsafe { *at } as char)
    }
}

impl Args<u8> for ExitCode {
    fn augment(usage: String, extra: u8) -> String {
        let bytes = [extra, extra];
        let at = bytes.as_ptr();
        format!("{usage} {}", unsafe { *at } as char)
    }
}

impl Parser for FileType {
    fn from_text(text: &str) -> Result<Self, String> {
        [FileType::File, FileType::Directory]
            .into_iter()
            .find(|t| t.to_possible_value().matches(text))
            .ok_or_else(|| format!("no type `{text}`"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ExitCode {
    Success,
    HasResults(bool),
    GeneralError,
}

impl ExitCode {
    fn is_error(self) -> bool {
        !matches!(self, ExitCode::Success | ExitCode::HasResults(_))
    }
}

fn merge(results: impl IntoIterator<Item = ExitCode>) -> ExitCode {
    if results.into_iter().any(ExitCode::is_error) {
        return ExitCode::GeneralError;
    }
    ExitCode::Success
}

fn separated(path: &str, by: &str) -> String {
    path.replace(MAIN_SEPARATOR, by)
}

fn main() {
    for text in ["f", "dir", "x"] {
        println!("{:?}", FileType::try_parse(text));
    }
    let none = PossibleValue::new("a").alias("b").alias(Resettable::Reset);
    println!("{} {}", none.matches("a"), none.matches("b"));
    for names in [vec![], vec!["p".to_string()]] {
        let first = PossibleValue::first_of(&names, "q");
        println!("{} {}", first.matches("p"), first.matches("q"));
    }
    let described = Described::new(FileType::File);
    println!("{} {}", described.matches("d"), described.matches("f"));
    println!(
        "{}",
        <FileType as Args<u8>>::augment("find".to_string(), b'x')
    );
    println!(
        "{}",
        <ExitCode as Args<u8>>::augment("exit".to_string(), b'y')
    );
    println!("{:?}", merge([ExitCode::Success]));
    println!(
        "{:?}",
        merge(vec![ExitCode::GeneralError, ExitCode::Success])
    );
    println!("{:?}", merge([ExitCode::HasResults(true)]));
    println!(
        "{} {}",
        separated("a/b/c", "::"),
        "a b".replace(' ', MAIN_SEPARATOR_STR)
    );
}
