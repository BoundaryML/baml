//! An impl that gives an enum of two variants for a type of its trait that
//! has a bound: BAML has no `implements` for it, so what gives a value of its
//! type to a type parameter of the trait stays in Rust.

trait Row {
    fn push(&mut self, n: u32);
    fn end(self) -> u32;
}
trait Sheet {
    type Row: Row;
    fn row(self) -> Self::Row;
    fn blank(self) -> u32;
}

enum Cells {
    Sum { total: u32 },
    Count { seen: u32 },
}
impl Row for Cells {
    fn push(&mut self, n: u32) {
        match self {
            Cells::Sum { total } => *total += n,
            Cells::Count { seen } => *seen += 1,
        }
    }
    fn end(self) -> u32 {
        match self {
            Cells::Sum { total } => total,
            Cells::Count { seen } => seen,
        }
    }
}

struct Page {
    counting: bool,
}
impl Sheet for Page {
    type Row = Cells;
    fn row(self) -> Cells {
        if self.counting {
            Cells::Count { seen: 0 }
        } else {
            Cells::Sum { total: 0 }
        }
    }
    fn blank(self) -> u32 {
        u32::from(self.counting)
    }
}

fn filled<S: Sheet>(sheet: S, cells: &[u32]) -> u32 {
    let mut row = sheet.row();
    for n in cells {
        row.push(*n);
    }
    row.end()
}
fn blank<S: Sheet>(sheet: S) -> u32 {
    sheet.blank()
}
fn summed(cells: &[u32]) -> u32 {
    filled(Page { counting: false }, cells)
}
fn counted(cells: &[u32]) -> u32 {
    filled(Page { counting: true }, cells) + blank(Page { counting: true })
}

fn main() {
    println!("{}", summed(&[1, 2, 3]));
    println!("{}", counted(&[1, 2, 3]));
    println!("{}", blank(Page { counting: false }));
}
