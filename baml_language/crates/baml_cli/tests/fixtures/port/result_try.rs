use std::process::ExitCode;

type Outcome<T> = Result<T, usize>;

fn search(n: usize) -> Outcome<bool> {
    if n > 1 { Err(n) } else { Ok(n == 1) }
}

fn run(n: usize) -> Outcome<ExitCode> {
    let found = search(n)?;
    Ok(if found {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn score(n: usize) -> usize {
    match run(n) {
        Ok(_) => 0,
        Err(error) => error + 10,
    }
}

#[test]
fn propagates_error() {
    assert_eq!(score(1), 0);
    assert_eq!(score(0), 0);
    assert_eq!(score(7), 17);
}
