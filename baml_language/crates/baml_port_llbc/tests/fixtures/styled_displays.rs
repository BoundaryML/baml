//! Wrappers that format the value they borrow inside a prefix and a suffix,
//! the prefix a constant of a type parameter's trait, as `owo_colors` has.
use std::fmt::{self, Display, Formatter};
use std::marker::PhantomData;

trait Color {
    const FG: &'static str;
}
struct Blue;
impl Color for Blue {
    const FG: &'static str = "<blue>";
}
struct Red;
impl Color for Red {
    const FG: &'static str = "<red>";
}

struct Fg<'a, C: Color, T: ?Sized>(&'a T, PhantomData<C>);
impl<C: Color, T: ?Sized + Display> Display for Fg<'_, C, T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(C::FG)?;
        <T as Display>::fmt(self.0, f)?;
        f.write_str("</>")
    }
}

struct Bold<'a, T: ?Sized>(&'a T);
impl<T: ?Sized + Display> Display for Bold<'_, T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("<b>")?;
        <_ as Display>::fmt(&self.0, f)?;
        f.write_str("</b>")
    }
}

trait Colorize {
    fn blue(&self) -> Fg<'_, Blue, Self> {
        Fg(self, PhantomData)
    }
    fn red(&self) -> Fg<'_, Red, Self> {
        Fg(self, PhantomData)
    }
    fn bold(&self) -> Bold<'_, Self> {
        Bold(self)
    }
}
impl<T: ?Sized> Colorize for T {}

#[derive(Clone, Copy)]
enum Style {
    Blue,
    Bold,
    Red,
}

struct Styled<T> {
    value: T,
    style: Option<Style>,
}

impl<T> Styled<T> {
    fn when(mut self, condition: bool) -> Self {
        if !condition {
            self.style = None;
        }
        self
    }
}

impl<T: Display> Display for Styled<T> {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self.style {
            None => self.value.fmt(f),
            Some(Style::Blue) => self.value.blue().fmt(f),
            Some(Style::Bold) => self.value.bold().fmt(f),
            Some(Style::Red) => self.value.red().fmt(f),
        }
    }
}

fn styled<T: Display>(value: T, style: Style) -> Styled<T> {
    Styled {
        value,
        style: Some(style),
    }
}

fn heading(name: &str, failed: u32) -> String {
    let title = styled(format!("{name}: {failed} failed"), Style::Bold);
    let count = styled(failed, Style::Red).when(failed > 0);
    format!("{title} ({count})")
}

#[test]
fn wrappers_format_what_they_borrow() {
    assert_eq!(format!("{}", 7.blue()), "<blue>7</>");
    assert_eq!("x".red().to_string(), "<red>x</>");
    assert_eq!(format!("{}", String::from("y").bold()), "<b>y</b>");
}

#[test]
fn styles_are_chosen_when_formatted() {
    assert_eq!(heading("unit", 2), "<b>unit: 2 failed</b> (<red>2</>)");
    assert_eq!(heading("unit", 0), "<b>unit: 0 failed</b> (0)");
    assert_eq!(styled("z", Style::Blue).to_string(), "<blue>z</>");
}

fn main() {}
