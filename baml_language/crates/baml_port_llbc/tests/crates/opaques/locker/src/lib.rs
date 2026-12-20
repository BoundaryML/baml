//! Stands for a crate that stays in Rust whole and is not translated: the
//! crates that use it see its types without what they hold.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

/// Like `anyhow::Error`: an error only this crate can look into, which any
/// other error converts into.
pub struct Fault {
    code: u32,
    cause: Box<dyn std::error::Error + Send + Sync>,
}

impl Fault {
    pub fn new(code: u32, why: &str) -> Fault {
        Fault {
            code,
            cause: why.into(),
        }
    }

    pub fn code(&self) -> u32 {
        self.code
    }
}

impl fmt::Debug for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fault({}, {:?})", self.code, self.cause.to_string())
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fault {}: {}", self.code, self.cause)
    }
}

impl<E: std::error::Error + Send + Sync + 'static> From<E> for Fault {
    fn from(cause: E) -> Fault {
        Fault {
            code: 1,
            cause: Box::new(cause),
        }
    }
}

/// Like clap's `Command`: built by passing it through the functions of
/// its crate.
pub struct Tally {
    name: String,
    counts: Vec<u32>,
}

impl Tally {
    pub fn new(name: &str) -> Tally {
        Tally {
            name: name.to_owned(),
            counts: vec![],
        }
    }

    pub fn with(mut self, count: u32) -> Tally {
        self.counts.push(count);
        self
    }

    pub fn note(&mut self, count: u32) {
        self.counts.push(count);
    }

    pub fn total(&self) -> u32 {
        self.counts.iter().sum()
    }

    pub fn checked(self, most: u32) -> Result<Tally, Fault> {
        if self.total() > most {
            return Err(Fault::new(2, &format!("{} is over {most}", self.name)));
        }
        Ok(self)
    }
}

impl Drop for Tally {
    fn drop(&mut self) {
        println!("closed {} at {}", self.name, self.total());
    }
}

/// Shared within one thread, so no other thread may get one.
pub struct Scratch {
    cells: Rc<RefCell<Vec<u32>>>,
}

impl Scratch {
    pub fn new() -> Scratch {
        Scratch {
            cells: Rc::default(),
        }
    }

    pub fn push(&self, cell: u32) {
        self.cells.borrow_mut().push(cell);
    }

    pub fn sum(&self) -> u32 {
        self.cells.borrow().iter().sum()
    }
}

/// Like `http::Request<T>`: holds a value of the caller's choosing.
pub struct Sealed<T> {
    item: T,
    opened: u32,
}

impl<T> Sealed<T> {
    pub fn new(item: T) -> Sealed<T> {
        Sealed { item, opened: 0 }
    }

    pub fn peek(&mut self) -> &T {
        self.opened += 1;
        &self.item
    }

    pub fn open(self) -> (T, u32) {
        (self.item, self.opened)
    }
}

/// Like `http::StatusCode`: two of them are equal when what they hold is.
#[derive(PartialEq)]
pub struct Grade(u16);

impl Grade {
    pub fn of(points: u16) -> Grade {
        Grade(points / 10)
    }
}
