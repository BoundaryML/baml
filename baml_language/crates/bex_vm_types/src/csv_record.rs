use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::Meter;

#[derive(Debug)]
pub struct CsvHeader {
    pub names: Vec<String>,
    pub index: HashMap<String, usize>,
    pub dup: HashSet<String>,
}

impl CsvHeader {
    pub fn new(names: Vec<String>) -> Self {
        let mut index = HashMap::new();
        let mut dup = HashSet::new();
        for (i, n) in names.iter().enumerate() {
            if index.contains_key(n) {
                dup.insert(n.clone());
            } else {
                index.insert(n.clone(), i);
            }
        }
        CsvHeader { names, index, dup }
    }

    pub fn measure(&self, meter: &mut Meter) {
        meter.bytes(self.names.capacity() * size_of::<String>());
        meter.bytes(self.index.capacity() * size_of::<(String, usize)>());
        meter.bytes(self.dup.capacity() * size_of::<String>());
        for name in self
            .names
            .iter()
            .chain(self.index.keys())
            .chain(self.dup.iter())
        {
            meter.bytes(name.capacity());
        }
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub struct CsvCell {
    pub text: String,
    pub quoted: bool,
}

#[derive(Debug)]
pub struct CsvRecord {
    pub cells: Vec<CsvCell>,
    pub header: Option<Arc<CsvHeader>>,
    pub null_values: Arc<[String]>,
    pub byte: i64,
    pub line: i64,
    pub record: i64,
}

impl PartialEq for CsvRecord {
    fn eq(&self, other: &Self) -> bool {
        self.cells == other.cells
            && match (&self.header, &other.header) {
                (Some(mine), Some(theirs)) => mine.names == theirs.names,
                (Some(_), None) | (None, Some(_)) => false,
                (None, None) => true,
            }
            && self.null_values == other.null_values
            && self.byte == other.byte
            && self.line == other.line
            && self.record == other.record
    }
}

impl Eq for CsvRecord {}

impl std::hash::Hash for CsvRecord {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.cells.hash(state);
        self.header.as_ref().map(|h| &h.names).hash(state);
        self.null_values.hash(state);
        self.byte.hash(state);
        self.line.hash(state);
        self.record.hash(state);
    }
}

impl CsvRecord {
    pub fn measure(&self, meter: &mut Meter) {
        meter.bytes(self.cells.capacity() * size_of::<CsvCell>());
        for cell in &self.cells {
            meter.bytes(cell.text.capacity());
        }
        if let Some(header) = &self.header {
            meter.shared(header, |meter| header.measure(meter));
        }
        meter.shared(&self.null_values, |meter| {
            for value in self.null_values.iter() {
                meter.bytes(value.capacity());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_counts_text_and_deduplicates_shared_header_and_null_values() {
        let header = Arc::new(CsvHeader::new(vec!["h".repeat(10_000)]));
        let null_values: Arc<[String]> = Arc::from(vec!["n".repeat(20_000)]);
        let record = CsvRecord {
            cells: vec![CsvCell {
                text: "c".repeat(30_000),
                quoted: false,
            }],
            header: Some(header),
            null_values,
            byte: 0,
            line: 1,
            record: 1,
        };
        let mut meter = Meter::census();
        record.measure(&mut meter);
        let first = meter.total();
        assert!(first >= 70_000);
        record.measure(&mut meter);
        assert_eq!(
            meter.total() - first,
            record.cells.capacity() * size_of::<CsvCell>() + 30_000
        );
    }
}
