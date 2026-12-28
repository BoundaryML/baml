//! `ops::ControlFlow` as a value, and with `?`.
use std::ops::ControlFlow;

#[derive(Debug, PartialEq)]
pub struct Halt {
    code: i32,
}

pub fn step(n: i32) -> ControlFlow<Halt, i32> {
    if n < 0 {
        return ControlFlow::Break(Halt { code: n });
    }
    ControlFlow::Continue(n * 2)
}

pub fn run(steps: &[i32]) -> i32 {
    let mut total = 0;
    for n in steps {
        match step(*n) {
            ControlFlow::Continue(v) => total += v,
            ControlFlow::Break(halt) => return total + halt.code,
        }
    }
    total
}

pub fn both(a: i32, b: i32) -> ControlFlow<Halt, i32> {
    let a = step(a)?;
    let b = step(b)?;
    ControlFlow::Continue(a + b)
}

pub fn stops(n: i32) -> ControlFlow<()> {
    if n > 3 {
        ControlFlow::Break(())
    } else {
        ControlFlow::Continue(())
    }
}

pub fn maybe(n: Option<i32>) -> ControlFlow<Option<i32>, i32> {
    match n {
        Some(n) if n > 0 => ControlFlow::Continue(n),
        n => ControlFlow::Break(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matched() {
        assert_eq!(run(&[1, 2, 3]), 12);
        assert_eq!(run(&[1, 2, -5, 3]), 1);
    }

    #[test]
    fn tried() {
        assert_eq!(both(1, 2), ControlFlow::Continue(6));
        assert_eq!(both(1, -2), ControlFlow::Break(Halt { code: -2 }));
        assert_eq!(both(-1, -2), ControlFlow::Break(Halt { code: -1 }));
    }

    #[test]
    fn asked() {
        assert!(stops(4).is_break());
        assert!(stops(3).is_continue());
    }

    #[test]
    fn optional() {
        assert_eq!(maybe(Some(1)), ControlFlow::Continue(1));
        assert_eq!(maybe(Some(-1)), ControlFlow::Break(Some(-1)));
        assert_eq!(maybe(None), ControlFlow::Break(None));
    }
}
