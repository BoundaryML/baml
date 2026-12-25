//! A binary whose `main` gives a `Result`, which the Rust runtime reports.

fn parse(arg: &str) -> Result<u32, String> {
    arg.parse().map_err(|_| format!("not a number: {arg}"))
}

fn main() -> Result<(), String> {
    let more = std::env::var("FALLIBLE_MORE").unwrap_or("2".to_string());
    let total = parse("40")? + parse(&more)?;
    println!("{total}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse("7"), Ok(7));
        assert_eq!(parse("x"), Err("not a number: x".to_string()));
    }
}
