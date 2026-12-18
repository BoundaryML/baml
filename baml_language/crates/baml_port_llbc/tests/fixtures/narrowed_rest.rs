//! A pair of results matched at once: the arm for what is left of the first
//! tests the second again, which BAML has narrowed by then.

fn digit(text: &str) -> Result<u32, String> {
    match text.parse::<u32>() {
        Ok(n) if n < 10 => Ok(n),
        Ok(n) => Err(format!("{n} is no digit")),
        Err(_) => Err(format!("{text} is no number")),
    }
}
fn ended(open: &mut u32) -> Result<(), String> {
    if *open == 0 {
        return Err("nothing to end".to_string());
    }
    *open -= 1;
    Ok(())
}
fn both(text: &str, open: &mut u32) -> Result<u32, String> {
    let ret = digit(text);
    match (ret, ended(open)) {
        (Ok(ret), Ok(())) => Ok(ret),
        (Err(err), _) | (_, Err(err)) => Err(err),
    }
}

#[test]
fn the_first_error_wins() {
    assert_eq!(both("3", &mut 1), Ok(3));
    assert_eq!(both("30", &mut 1), Err("30 is no digit".to_string()));
    assert_eq!(both("x", &mut 0), Err("x is no number".to_string()));
    assert_eq!(both("3", &mut 0), Err("nothing to end".to_string()));
}

fn main() {}
