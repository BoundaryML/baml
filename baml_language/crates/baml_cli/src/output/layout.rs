//! The text layouts reports share: tables and labeled fields.
//!
//! A layout styles its own structure (headers and labels are dim); cells and
//! values arrive already styled by the report, so widths are measured without
//! escape codes. Under a heading, rows are indented by two spaces.

use std::{
    borrow::Cow,
    io::{self, Write},
};

use console::Alignment;

use super::Style;

const INDENT: &str = "  ";
const GAP: &str = "  ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align {
    Left,
    Right,
}

/// A table column: its header and how its cells align.
#[derive(Clone, Debug)]
pub(crate) struct Column {
    header: Cow<'static, str>,
    align: Align,
}

impl Column {
    /// A left-aligned column.
    pub(crate) const fn text(header: &'static str) -> Self {
        Self {
            header: Cow::Borrowed(header),
            align: Align::Left,
        }
    }

    /// A right-aligned column, for numbers.
    pub(crate) const fn number(header: &'static str) -> Self {
        Self {
            header: Cow::Borrowed(header),
            align: Align::Right,
        }
    }

    pub(crate) fn new(header: impl Into<Cow<'static, str>>, align: Align) -> Self {
        Self {
            header: header.into(),
            align,
        }
    }
}

/// Rows under a dim header row, every column as wide as its widest cell.
/// The header row is left out when every header is empty.
pub(crate) struct Table<'a> {
    heading: Option<String>,
    columns: Cow<'a, [Column]>,
    rows: Vec<Vec<String>>,
}

impl<'a> Table<'a> {
    pub(crate) fn new(columns: impl Into<Cow<'a, [Column]>>, rows: Vec<Vec<String>>) -> Self {
        Self {
            heading: None,
            columns: columns.into(),
            rows,
        }
    }

    /// A heading line, as the report styled it, with the rows indented under it.
    pub(crate) fn heading(mut self, heading: impl Into<String>) -> Self {
        self.heading = Some(heading.into());
        self
    }

    pub(crate) fn write(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let indent = write_heading(out, self.heading.as_deref())?;
        let headers: Vec<&str> = self.columns.iter().map(|c| c.header.as_ref()).collect();
        let mut widths: Vec<usize> = headers.iter().map(|h| width(h)).collect();
        for row in &self.rows {
            for (width_so_far, cell) in widths.iter_mut().zip(row) {
                *width_so_far = (*width_so_far).max(width(cell));
            }
        }
        let line = |cells: &mut dyn Iterator<Item = &str>| -> String {
            let padded: Vec<String> = cells
                .zip(&*self.columns)
                .zip(&widths)
                .map(|((cell, column), &width)| {
                    let align = match column.align {
                        Align::Left => Alignment::Left,
                        Align::Right => Alignment::Right,
                    };
                    console::pad_str(cell, width, align, None).into_owned()
                })
                .collect();
            padded.join(GAP).trim_end().to_owned()
        };
        if headers.iter().any(|header| !header.is_empty()) {
            let header = line(&mut headers.iter().copied());
            writeln!(out, "{indent}{}", style.dim(header))?;
        }
        for row in &self.rows {
            writeln!(out, "{indent}{}", line(&mut row.iter().map(String::as_str)))?;
        }
        Ok(())
    }
}

/// One thing's values: a dim label column, then each value.
pub(crate) struct Fields {
    heading: Option<String>,
    fields: Vec<(Cow<'static, str>, String)>,
}

impl Fields {
    pub(crate) fn new(fields: Vec<(Cow<'static, str>, String)>) -> Self {
        Self {
            heading: None,
            fields,
        }
    }

    /// A heading line, as the report styled it, with the fields indented under it.
    pub(crate) fn heading(mut self, heading: impl Into<String>) -> Self {
        self.heading = Some(heading.into());
        self
    }

    pub(crate) fn write(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let indent = write_heading(out, self.heading.as_deref())?;
        let label_width = self
            .fields
            .iter()
            .map(|(label, _)| width(label))
            .max()
            .unwrap_or(0);
        for (label, value) in &self.fields {
            let label = console::pad_str(label, label_width, Alignment::Left, None);
            writeln!(out, "{indent}{}{GAP}{}", style.dim(label), value)?;
        }
        Ok(())
    }
}

/// A dim line of secondary text.
pub(crate) fn hint(out: &mut dyn Write, style: &Style, text: &str) -> io::Result<()> {
    writeln!(out, "{}", style.dim(text))
}

fn write_heading(out: &mut dyn Write, heading: Option<&str>) -> io::Result<&'static str> {
    match heading {
        Some(heading) => {
            writeln!(out, "{heading}")?;
            Ok(INDENT)
        }
        None => Ok(""),
    }
}

fn width(text: &str) -> usize {
    console::measure_text_width(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(write: impl FnOnce(&mut Vec<u8>, &Style) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        write(&mut out, &Style::new(false, false)).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn tables_pad_columns_and_align_numbers_right() {
        let table = Table::new(
            vec![
                Column::text("NAME"),
                Column::number("COUNT"),
                Column::text("ID"),
            ],
            vec![
                vec!["alpha".into(), "7".into(), "a".into()],
                vec!["b".into(), "1200".into(), "bb".into()],
            ],
        );
        assert_eq!(
            text(|out, style| table.write(out, style)),
            "NAME   COUNT  ID\nalpha      7  a\nb       1200  bb\n"
        );
    }

    #[test]
    fn a_heading_indents_the_rows_and_empty_headers_are_left_out() {
        let table = Table::new(
            vec![Column::text(""), Column::number("")],
            vec![vec!["files".into(), "3".into()]],
        )
        .heading("Overview");
        assert_eq!(
            text(|out, style| table.write(out, style)),
            "Overview\n  files  3\n"
        );
    }

    #[test]
    fn widths_ignore_escape_codes() {
        let styled = Style::new(true, false);
        let table = Table::new(
            vec![Column::text("A"), Column::text("B")],
            vec![
                vec![styled.good("on"), "x".into()],
                vec!["long".into(), "y".into()],
            ],
        );
        let rendered = text(|out, _| table.write(out, &Style::new(false, false)));
        let plain = console::strip_ansi_codes(&rendered);
        assert_eq!(plain, "A     B\non    x\nlong  y\n");
    }

    #[test]
    fn fields_align_values_after_the_longest_label() {
        let fields = Fields::new(vec![
            ("Name".into(), "test".into()),
            ("Data volume".into(), "0 B".into()),
        ]);
        assert_eq!(
            text(|out, style| fields.write(out, style)),
            "Name         test\nData volume  0 B\n"
        );
    }
}
