//! Builders in the way of `clap_builder`: what they take is anything that
//! converts to their own types.

#[derive(Clone, Debug, PartialEq)]
pub struct Str(String);

impl From<&'static str> for Str {
    fn from(s: &'static str) -> Self {
        Str(s.to_string())
    }
}

impl From<char> for Str {
    fn from(c: char) -> Self {
        Str(c.to_string())
    }
}

#[derive(Clone, Debug)]
pub enum Resettable<T> {
    Value(T),
    Reset,
}

impl<T> Resettable<T> {
    fn into_option(self) -> Option<T> {
        match self {
            Resettable::Value(t) => Some(t),
            Resettable::Reset => None,
        }
    }
}

pub trait IntoResettable<T> {
    fn into_resettable(self) -> Resettable<T>;
}

impl<T> IntoResettable<T> for Resettable<T> {
    fn into_resettable(self) -> Resettable<T> {
        self
    }
}

impl<I: Into<Str>> IntoResettable<Str> for I {
    fn into_resettable(self) -> Resettable<Str> {
        Resettable::Value(self.into())
    }
}

#[derive(Clone, Debug)]
pub struct PossibleValue {
    name: Str,
    aliases: Vec<Str>,
}

impl PossibleValue {
    pub fn new(name: impl Into<Str>) -> Self {
        PossibleValue {
            name: name.into(),
            aliases: vec![],
        }
    }

    pub fn alias(mut self, name: impl IntoResettable<Str>) -> Self {
        if let Some(name) = name.into_resettable().into_option() {
            self.aliases.push(name);
        } else {
            self.aliases.clear();
        }
        self
    }

    /// Kept in Rust, where only text that lasts converts to a `Str`.
    pub fn first_of(names: &[String], otherwise: impl Into<Str>) -> Self {
        if names.is_empty() {
            return PossibleValue::new(otherwise);
        }
        let at = names.as_ptr();
        let first = unsafe { &*at };
        PossibleValue {
            name: Str(first.clone()),
            aliases: vec![],
        }
    }

    pub fn matches(&self, value: &str) -> bool {
        self.name.0 == value || self.aliases.iter().any(|a| a.0 == value)
    }
}

pub trait CommandFactory: Sized {
    fn command() -> String;
}

pub trait Args<T> {
    fn augment(usage: String, extra: T) -> String;
}

pub trait ValueEnum {
    fn described(&self) -> Option<PossibleValue>;
}

/// Takes any type's values, and calls the method in Rust only.
pub struct Described(Box<dyn ValueEnum>);

impl Described {
    pub fn new(of: impl ValueEnum + 'static) -> Self {
        Described(Box::new(of))
    }

    pub fn matches(&self, value: &str) -> bool {
        let of = std::ptr::from_ref(&self.0);
        let described = unsafe { (*of).described() };
        described.is_some_and(|d| d.matches(value))
    }
}

pub trait Parser: CommandFactory {
    fn from_text(text: &str) -> Result<Self, String>;

    fn try_parse(text: &str) -> Result<Self, String> {
        Self::from_text(text).map_err(format_error::<Self>)
    }
}

fn format_error<I: CommandFactory>(err: String) -> String {
    format!("{}: {err}", I::command())
}
