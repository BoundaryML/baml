use std::fmt;
use std::io;

#[derive(Debug)]
enum AppError {
    Io(io::Error),
    Bad(String),
}

impl From<io::Error> for AppError {
    fn from(err: io::Error) -> AppError {
        AppError::Io(err)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            AppError::Io(ref err) => write!(f, "I/O error: {}", err),
            AppError::Bad(ref msg) => write!(f, "bad input: {}", msg),
        }
    }
}

fn open(name: &str) -> Result<usize, io::Error> {
    if name.starts_with('/') {
        Ok(name.len())
    } else {
        Err(io::Error::new(io::ErrorKind::NotFound, format!("{} not found", name)))
    }
}

fn load(name: &str) -> Result<usize, AppError> {
    if name.is_empty() {
        return Err(AppError::Bad("empty".to_string()));
    }
    let n = open(name)?;
    Ok(n * 2)
}

pub fn status(name: &str) -> String {
    match load(name) {
        Ok(n) => format!("loaded {}", n),
        Err(err) => err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts() {
        assert_eq!(status("/ab"), "loaded 6");
        assert_eq!(status("x"), "I/O error: x not found");
        assert_eq!(status(""), "bad input: empty");
    }
}
