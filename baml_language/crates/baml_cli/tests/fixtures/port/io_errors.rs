use std::io;

#[derive(Debug)]
enum Error {
    Io(io::Error),
    Empty,
}

fn check(name: &str) -> Result<usize, Error> {
    if name.is_empty() {
        return Err(Error::Empty);
    }
    if name == "missing" {
        return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, "no such file")));
    }
    if name == "bad" {
        return Err(Error::Io(io::Error::other(format!("bad name {}", name))));
    }
    Ok(name.len())
}

fn describe(name: &str) -> String {
    match check(name) {
        Ok(n) => format!("ok {}", n),
        Err(Error::Io(err)) => {
            let kind = if err.kind() == io::ErrorKind::NotFound { "nf" } else { "other" };
            format!("{} {}", kind, err)
        }
        Err(Error::Empty) => "empty".to_string(),
    }
}

struct Branches {
    groups: Vec<Vec<u32>>,
}

impl Branches {
    fn push(&mut self, value: u32) -> bool {
        if let Some(ref mut last) = self.groups.last_mut() {
            last.push(value);
            return true;
        }
        false
    }
}

pub fn report(name: &str) -> String {
    let mut branches = Branches { groups: vec![] };
    let pushed = branches.push(1);
    branches.groups.push(vec![]);
    branches.push(2);
    branches.push(3);
    let n = check("abc").expect("valid name");
    format!(
        "{}/{}/{}/{}/{}",
        describe(name),
        pushed,
        branches.groups[0].len(),
        n,
        describe("bad")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports() {
        assert_eq!(report("missing"), "nf no such file/false/2/3/other bad name bad");
        assert_eq!(report(""), "empty/false/2/3/other bad name bad");
    }

    #[test]
    #[should_panic]
    fn expect_panics() {
        check("").expect("needs a name");
        report("x");
    }
}
