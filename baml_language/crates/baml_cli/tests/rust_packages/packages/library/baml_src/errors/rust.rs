use baml_library::{
    Array, AsyncBaml, Baml, BamlStr, DivisionByZero, Handle, Throws, baml_todo, impls,
    root::errors::{EitherError, Failure, NotFound, OrListError, OrTextError, ParseError},
};

use crate::Package;

fn not_found(id: &str) -> NotFound {
    NotFound { id: id.into() }
}

impl impls::root::errors::Namespace for Package {
    fn find(id: BamlStr) -> Result<BamlStr, Throws<NotFound>> {
        if id.is_empty() {
            return Err(not_found("id").into());
        }
        Ok(format!("found {id}").into())
    }

    fn parse(text: BamlStr) -> Result<i64, Throws<ParseError>> {
        Ok(text.parse().map_err(ParseError::from_display)?)
    }

    fn either(which: i64) -> Result<i64, Throws<EitherError>> {
        match which {
            1 => Err(not_found("1").into()),
            2 => Err(ParseError::new("2").into()),
            _ => Ok(which),
        }
    }

    fn either_by_name(which: i64) -> Result<i64, Throws<Failure>> {
        match which {
            1 => Err(not_found("1").into()),
            2 => Err(ParseError::new("2").into()),
            _ => Ok(which),
        }
    }

    fn or_text(which: i64) -> Result<i64, Throws<OrTextError>> {
        match which {
            1 => Err(Throws::Error(OrTextError::String("one".into()))),
            2 => Err(ParseError::new("2").into()),
            _ => Ok(which),
        }
    }

    fn or_list(which: i64) -> Result<i64, Throws<OrListError>> {
        match which {
            1 => Err(Throws::Error(OrListError::Int(7))),
            _ => Ok(which),
        }
    }

    fn divide(a: i64, b: i64) -> Result<i64, Throws<ParseError>> {
        if b == 0 {
            return Err(DivisionByZero { dividend: a.into() }.into());
        }
        Ok(a / b)
    }

    fn crash() -> i64 {
        panic!("boom")
    }

    fn not_written() -> i64 {
        baml_todo!("root.errors.not_written")
    }

    fn crash_with_handles<'s>(baml: &mut Baml<'s>, numbers: Handle<'s, Array<i64>>) -> i64 {
        let _text = baml.alloc_str("a new object");
        panic!("{} number", baml.get(&numbers).len())
    }

    async fn crash_async(baml: &mut AsyncBaml<'_>) -> Result<i64, Throws> {
        baml.spawn_blocking(|| ()).await;
        panic!("later")
    }
}
