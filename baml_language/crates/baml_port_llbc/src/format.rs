//! `fmt::Arguments` as template strings.

use crate::ir::{Expr, Lit, Op, Shown};

/// The options of a placeholder, as `core::fmt::FormattingOptions` has them.
#[derive(Clone, Copy)]
struct Options {
    flags: u32,
    width: Option<u16>,
    precision: Option<u16>,
}

impl Options {
    const FILL: u32 = 0x1F_FFFF;
    const ALTERNATE: u32 = 1 << 23;
    const ZERO_PAD: u32 = 1 << 24;
    const WIDTH: u32 = 1 << 27;
    const PRECISION: u32 = 1 << 28;
    const ALIGN: u32 = 3 << 29;
    /// A space fill and no alignment.
    const DEFAULT: Self = Options {
        flags: 0x20 | Self::ALIGN,
        width: None,
        precision: None,
    };

    fn has(self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    /// `x`, of the kind `shown`, as these options format it. `None` for those
    /// with no counterpart: a sign, a debug in hexadecimal, and all options on
    /// a value that formats itself, which may heed them or not.
    fn format(self, x: Expr, shown: Shown) -> Option<Expr> {
        let layout = Self::FILL | Self::ZERO_PAD | Self::WIDTH | Self::PRECISION | Self::ALIGN;
        if self.flags & !(layout | Self::ALTERNATE) != 0 {
            return None;
        }
        let int = |n: u16| Expr::int(n.into());
        let call = |f: &str, args| Expr::call(&format!("root.rstd.{f}"), args);
        let x = match (shown, self.precision) {
            (Shown::Float { .. }, Some(digits)) => call("float_fixed", vec![x, int(digits)]),
            (Shown::Float { single: false }, None) => call("float_text", vec![x]),
            (Shown::Text, Some(most)) => call("str_first", vec![x, int(most)]),
            (Shown::Hex { upper }, None) => {
                let upper = Expr::Lit(Lit::Bool(upper));
                call(
                    "int_hex",
                    vec![x, upper, Expr::Lit(Lit::Bool(self.has(Self::ALTERNATE)))],
                )
            }
            (Shown::Float { single: true }, None) | (_, Some(_)) => return None,
            (Shown::Other, _) if self.width.is_some() || self.has(Self::ALTERNATE) => return None,
            // Nothing to add to a number or to text.
            _ => x,
        };
        let Some(width) = self.width else {
            return Some(x);
        };
        if self.has(Self::ZERO_PAD) && shown != Shown::Text {
            return Some(call("pad_zeros", vec![x, int(width)]));
        }
        let fill = char::from_u32(self.flags & Self::FILL)?;
        let align = match (self.flags & Self::ALIGN) >> 29 {
            0 => "left",
            1 => "right",
            2 => "center",
            _ if shown == Shown::Text => "left",
            _ => "right",
        };
        let fill = Expr::str(fill.to_string());
        Some(call("pad", vec![x, int(width), fill, Expr::str(align)]))
    }
}

/// Decodes a `fmt::Arguments` template (the encoding in `core::fmt::rt`) into
/// a template string. Returns `None` for placeholders whose width or precision
/// is an argument, and for those [`Options::format`] has no way to format.
pub(crate) fn decode_format(template: &Expr, args: &Expr) -> Option<Expr> {
    let Expr::Array(bytes) = template else {
        return None;
    };
    let bytes: Vec<u8> = bytes
        .iter()
        .map(|b| match b {
            Expr::Lit(Lit::Int(n)) => u8::try_from(*n).ok(),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let Expr::Array(args) = args else { return None };
    let u16_at = |i: &mut usize| -> Option<u16> {
        let n = u16::from_le_bytes([*bytes.get(*i)?, *bytes.get(*i + 1)?]);
        *i += 2;
        Some(n)
    };
    let mut parts: Vec<(String, Option<Expr>)> = vec![];
    let mut lit = String::new();
    let (mut i, mut next) = (0, 0);
    while i < bytes.len() {
        let b = bytes[i];
        i += 1;
        if b == 0 {
            break;
        } else if b < 0x80 {
            lit.push_str(std::str::from_utf8(bytes.get(i..i + b as usize)?).ok()?);
            i += b as usize;
        } else if b == 0x80 {
            let n = u16_at(&mut i)? as usize;
            lit.push_str(std::str::from_utf8(bytes.get(i..i + n)?).ok()?);
            i += n;
        } else {
            // A width or a precision that is an argument.
            if b & 0b0011_0000 != 0 {
                return None;
            }
            let mut options = Options::DEFAULT;
            if b & 0b0001 != 0 {
                options.flags = u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?);
                i += 4;
            }
            // A width or a precision of zero is only a flag.
            options.width = options.has(Options::WIDTH).then_some(0);
            options.precision = options.has(Options::PRECISION).then_some(0);
            if b & 0b0010 != 0 {
                options.width = Some(u16_at(&mut i)?);
            }
            if b & 0b0100 != 0 {
                options.precision = Some(u16_at(&mut i)?);
            }
            if b & 0b1000 != 0 {
                next = u16_at(&mut i)? as usize;
            }
            let arg = args.get(next)?.clone();
            next += 1;
            let arg = match arg {
                Expr::Op(Op::FmtArg(shown), r) => fmt_arg(r, shown, options)?,
                arg => options.format(arg, Shown::Other)?,
            };
            parts.push((std::mem::take(&mut lit), Some(arg)));
        }
    }
    parts.push((lit, None));
    Some(Expr::Template(parts))
}

/// The value an `Op::FmtArg` formats to: the accessor's result for a handle,
/// else the value itself, which BAML formats.
fn fmt_arg(mut r: Vec<Expr>, shown: Shown, options: Options) -> Option<Expr> {
    let Some(accessor) = (r.len() == 2).then(|| r.pop()).flatten() else {
        return options.format(r.remove(0), shown);
    };
    let Expr::Path(f) = accessor else {
        unreachable!("an accessor path")
    };
    let alternate = Expr::Lit(Lit::Bool(options.has(Options::ALTERNATE)));
    let text = Expr::Call(f, vec![r.remove(0), alternate]);
    let plain = Options {
        flags: options.flags & !Options::ALTERNATE,
        ..options
    };
    plain.format(text, Shown::Other)
}

/// The value of an `Op::FmtArg` left outside a template.
pub(crate) fn bare_arg(r: Vec<Expr>, shown: Shown) -> Option<Expr> {
    fmt_arg(r, shown, Options::DEFAULT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(bytes: &[u8]) -> Expr {
        Expr::Array(
            bytes
                .iter()
                .map(|b| Expr::Lit(Lit::Int((*b).into())))
                .collect(),
        )
    }

    fn flags(alternate: bool) -> [u8; 4] {
        let f: u32 = 0x20 | (3 << 29) | if alternate { 1 << 23 } else { 0 };
        f.to_le_bytes()
    }

    #[test]
    fn alternate_formats_a_handle_through_its_accessor() {
        // "{:#} {}"
        let mut t = vec![0xC1];
        t.extend(flags(true));
        t.extend([1, b' ', 0xC0, 0]);
        let handle = Expr::Op(
            Op::FmtArg(Shown::Text),
            vec![Expr::Local(0), Expr::Path(vec!["H__display".into()])],
        );
        let plain = Expr::Op(Op::FmtArg(Shown::Text), vec![Expr::Local(1)]);
        let args = Expr::Array(vec![handle, plain]);
        let Some(Expr::Template(parts)) = decode_format(&template(&t), &args) else {
            panic!("not decoded");
        };
        assert_eq!(
            parts[0].1,
            Some(Expr::Call(
                vec!["H__display".into()],
                vec![Expr::Local(0), Expr::Lit(Lit::Bool(true))]
            ))
        );
        assert_eq!(parts[1], (" ".into(), Some(Expr::Local(1))));
    }

    #[test]
    fn an_explicit_index_moves_the_next_argument() {
        // "{1}{}{0}": the implicit placeholder follows the explicit one.
        let t = template(&[0xC8, 1, 0, 0xC0, 0xC8, 0, 0, 0]);
        let x = Expr::Local;
        let args = Expr::Array(vec![x(0), x(1), x(2)]);
        let Some(Expr::Template(parts)) = decode_format(&t, &args) else {
            panic!("not decoded");
        };
        let used: Vec<_> = parts.into_iter().filter_map(|(_, e)| e).collect();
        assert_eq!(used, vec![x(1), x(2), x(0)]);
    }

    #[test]
    fn unsupported_options_are_not_decoded() {
        let x = Expr::Array(vec![Expr::Local(0)]);
        // `{:#}` on a value with no accessor.
        let mut t = vec![0xC1];
        t.extend(flags(true));
        t.push(0);
        assert!(decode_format(&template(&t), &x).is_none());
        // `{:5}`: a width, for a value that could ignore it.
        assert!(decode_format(&template(&[0xC2, 5, 0, 0]), &x).is_none());
    }

    #[test]
    fn a_width_pads_and_a_precision_rounds() {
        // "{:02x}{:.3}"
        let f: u32 = 0x20 | (3 << 29) | (1 << 24);
        let mut t = vec![0xC3];
        t.extend(f.to_le_bytes());
        t.extend([2, 0, 0xC4, 3, 0, 0]);
        let hex = Expr::Op(
            Op::FmtArg(Shown::Hex { upper: false }),
            vec![Expr::Local(0)],
        );
        let float = Expr::Op(
            Op::FmtArg(Shown::Float { single: false }),
            vec![Expr::Local(1)],
        );
        let args = Expr::Array(vec![hex, float]);
        let Some(Expr::Template(parts)) = decode_format(&template(&t), &args) else {
            panic!("not decoded");
        };
        let calls: Vec<String> = parts
            .iter()
            .filter_map(|(_, e)| match e {
                Some(Expr::Call(f, _)) => Some(f.join(".")),
                _ => None,
            })
            .collect();
        assert_eq!(calls, ["root.rstd.pad_zeros", "root.rstd.float_fixed"]);
    }
}
