//! Values a type parameter's bound must dispatch on that BAML has no class
//! for: enums, options, units, and types that share a BAML type.

use std::borrow::Cow;

trait Sink {
    type Out;
    fn put(&mut self, text: &str);
    fn field<T: ?Sized + Show>(&mut self, name: &str, value: &T);
    fn done(self) -> Self::Out;
}

trait Show {
    fn show<S: Sink>(&self, sink: &mut S);
    fn name(&self) -> String {
        "shown".to_string()
    }
}

#[derive(Default)]
struct Text {
    out: String,
}

impl Sink for Text {
    type Out = String;
    fn put(&mut self, text: &str) {
        self.out.push_str(text);
    }
    fn field<T: ?Sized + Show>(&mut self, name: &str, value: &T) {
        self.put(name);
        self.put("=");
        value.show(self);
        self.put(";");
    }
    fn done(self) -> String {
        self.out
    }
}

enum Data {
    Text { text: String },
    Bytes(Vec<u8>),
}

impl Show for Data {
    fn show<S: Sink>(&self, sink: &mut S) {
        match self {
            Data::Text { text } => sink.field("text", text),
            Data::Bytes(bytes) => sink.field("bytes", bytes),
        }
    }
    fn name(&self) -> String {
        "data".to_string()
    }
}

impl Show for str {
    fn show<S: Sink>(&self, sink: &mut S) {
        sink.put("'");
        sink.put(self);
        sink.put("'");
    }
}

impl Show for String {
    fn show<S: Sink>(&self, sink: &mut S) {
        self.as_str().show(sink);
    }
}

impl Show for char {
    fn show<S: Sink>(&self, sink: &mut S) {
        sink.put("char ");
        sink.put(&self.to_string());
    }
}

impl Show for i32 {
    fn show<S: Sink>(&self, sink: &mut S) {
        sink.put(&format!("{self}"));
    }
}

impl Show for u8 {
    fn show<S: Sink>(&self, sink: &mut S) {
        sink.put(&format!("0x{self:02x}"));
    }
}

impl Show for () {
    fn show<S: Sink>(&self, sink: &mut S) {
        sink.put("unit");
    }
}

impl<T: ?Sized + Show> Show for &T {
    fn show<S: Sink>(&self, sink: &mut S) {
        (**self).show(sink);
    }
    fn name(&self) -> String {
        (**self).name()
    }
}

impl<T: ?Sized + Show + ToOwned> Show for Cow<'_, T> {
    fn show<S: Sink>(&self, sink: &mut S) {
        (**self).show(sink);
    }
}

impl<T: Show> Show for Option<T> {
    fn show<S: Sink>(&self, sink: &mut S) {
        match self {
            Some(x) => sink.field("some", x),
            None => sink.put("none"),
        }
    }
}

impl<T: Show> Show for Vec<T> {
    fn show<S: Sink>(&self, sink: &mut S) {
        for x in self {
            sink.field(&x.name(), x);
        }
    }
}

fn text<T: Show>(x: T) -> String {
    let mut sink = Text::default();
    sink.field("it", &x);
    sink.done()
}

fn both<A: Show, B: Show>(a: &[A], b: Option<&B>) -> String {
    let mut sink = Text::default();
    for x in a {
        sink.field("a", x);
    }
    sink.field("b", &b);
    sink.done()
}

trait Label {
    fn label(&self) -> String;
}

impl Label for Data {
    fn label(&self) -> String {
        match self {
            Data::Text { text } => text.clone(),
            Data::Bytes(bytes) => format!("{} bytes", bytes.len()),
        }
    }
}

impl Label for i32 {
    fn label(&self) -> String {
        format!("i32 {self}")
    }
}

impl Label for u8 {
    fn label(&self) -> String {
        format!("u8 {self}")
    }
}

fn labels(all: &[Box<dyn Label>]) -> String {
    let all: Vec<String> = all.iter().map(|x| x.label()).collect();
    all.join(", ")
}

#[test]
fn makes_trait_objects() {
    let mut all: Vec<Box<dyn Label>> = vec![Box::new(1i32), Box::new(2u8)];
    for x in data() {
        all.push(Box::new(x));
    }
    assert_eq!(labels(&all), "i32 1, u8 2, hi, 2 bytes");
    let one: &dyn Label = &3u8;
    assert_eq!(one.label(), "u8 3");
}

fn data() -> Vec<Data> {
    vec![
        Data::Text {
            text: "hi".to_string(),
        },
        Data::Bytes(vec![1, 255]),
    ]
}

#[test]
fn wraps_enums() {
    let all = data();
    assert_eq!(text(&all[0]), "it=text='hi';;");
    assert_eq!(
        text(all),
        "it=data=text='hi';;data=bytes=shown=0x01;shown=0xff;;;;"
    );
}

#[test]
fn wraps_what_a_cow_holds() {
    let mark = 'c';
    assert_eq!(text(Cow::Borrowed(&mark)), "it=char c;");
    assert_eq!(text(&Cow::Borrowed("s")), "it='s';");
    assert_eq!(text(Cow::<u8>::Owned(7)), "it=0x07;");
}

#[test]
fn wraps_options() {
    assert_eq!(text(data().pop()), "it=some=bytes=shown=0x01;shown=0xff;;;;");
    assert_eq!(text(None::<Data>), "it=none;");
    assert_eq!(text(Some('c')), "it=some=char c;;");
    assert_eq!(text(vec![Some(1), None]), "it=shown=some=1;;shown=none;;");
}

#[test]
fn tells_types_of_one_kind_apart() {
    assert_eq!(text(7i32), "it=7;");
    assert_eq!(text(7u8), "it=0x07;");
    assert_eq!(text('x'), "it=char x;");
    assert_eq!(text("x"), "it='x';");
    assert_eq!(text(()), "it=unit;");
}

#[test]
fn wraps_parts_of_arguments() {
    assert_eq!(both(&[1u8, 2], Some(&data()[0])), "a=0x01;a=0x02;b=some=text='hi';;;");
    assert_eq!(both(&data()[..1], None::<&i32>), "a=text='hi';;b=none;");
}

/// Like `termcolor`'s `WriterInnerLock`: a generic enum whose parts have the
/// trait too.
enum Inner<W> {
    Plain(W),
    Loud(W),
}

impl<W: Show> Show for Inner<W> {
    fn show<S: Sink>(&self, sink: &mut S) {
        match self {
            Inner::Plain(x) => x.show(sink),
            Inner::Loud(x) => {
                x.show(sink);
                sink.put("!");
            }
        }
    }
}

struct Lock<T> {
    inner: T,
}

impl<T: Show> Show for Lock<T> {
    fn show<S: Sink>(&self, sink: &mut S) {
        self.inner.show(sink);
    }
}

fn shown<T: Show>(x: T) -> String {
    let mut text = Text::default();
    Lock { inner: x }.show(&mut text);
    text.done()
}

#[test]
fn generic_enums() {
    assert_eq!(shown(Inner::Plain(Data::Bytes(vec![]))).len(), shown(Data::Bytes(vec![])).len());
    assert_eq!(shown(Inner::Loud("a")), format!("{}!", shown("a")));
}
