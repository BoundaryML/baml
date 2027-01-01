fn is_layout_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n')
}

fn leading_whitespace(line: &str) -> &str {
    let end = line
        .char_indices()
        .find_map(|(index, character)| (!character.is_whitespace()).then_some(index))
        .unwrap_or(line.len());
    &line[..end]
}

fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let end = a
        .char_indices()
        .zip(b.chars())
        .take_while(|((_, ca), cb)| ca == cb)
        .map(|((i, ca), _)| i + ca.len_utf8())
        .last()
        .unwrap_or(0);
    &a[..end]
}

/// Strip the layout of a backtick string literal (BEP-049 §12).
///
/// 1. Normalize `\r\n` and lone `\r` to `\n` (§AA, TypeScript parity).
/// 2. Return single-line literals unchanged.
/// 3. For multiline literals, remove every leading line break and all
///    body-final ASCII layout whitespace.
/// 4. Strip the longest exact leading-whitespace prefix shared by nonblank
///    lines, empty ASCII-layout-only lines, and discard leading empty lines.
///
/// Dedenting runs on raw literal text before escapes are decoded. An authored
/// `\n` is therefore two non-whitespace characters here and survives the trim.
pub fn dedent_backtick(text: &str) -> String {
    let normalized = normalize_newlines(text);
    if !normalized.contains('\n') {
        return normalized.into_owned();
    }
    let body = normalized
        .trim_start_matches('\n')
        .trim_end_matches(is_layout_whitespace);
    let lines: Vec<&str> = body.lines().collect();
    let strip = common_indent(&lines);
    lines
        .iter()
        .map(|line| {
            if line
                .chars()
                .any(|character| !is_layout_whitespace(character))
            {
                line.strip_prefix(strip)
                    .expect("common indent must prefix every nonblank line")
            } else {
                ""
            }
        })
        .skip_while(|line| line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\r') {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    std::borrow::Cow::Owned(out)
}

fn common_indent<'a>(lines: &[&'a str]) -> &'a str {
    let mut common: Option<&'a str> = None;
    for line in lines
        .iter()
        .filter(|line| !line.chars().all(is_layout_whitespace))
    {
        let ws = leading_whitespace(line);
        common = Some(match common {
            None => ws,
            Some(prev) => common_prefix(prev, ws),
        });
    }
    common.unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedent_backtick_cases() {
        let empty_lines_input = ["", "        line1", "", "        ", "        line2"].join("\n");
        let cases: &[(&str, &str, &str)] = &[
            ("empty", "", ""),
            ("single_line", "hello", "hello"),
            ("uniform_indent_stripped", "    hello\n    world", "hello\nworld"),
            ("min_indent_is_smallest", "    hello\n  world", "  hello\nworld"),
            ("blank_lines_ignored_in_min_calc", "    hello\n\n    world", "hello\n\nworld"),
            ("tab_and_space_indent_do_not_mix", "\t- foo\n    - bar", "\t- foo\n    - bar"),
            ("nbsp_indent_is_preserved", " hello\n\u{00A0}world", " hello\n\u{00A0}world"),
            ("line_separator_indent_is_preserved", " xy\n\u{2028}xy", " xy\n\u{2028}xy"),
            (
                "shared_unicode_whitespace_is_still_indentation",
                "\n\u{00A0}hello\n\u{00A0}world\n",
                "hello\nworld",
            ),
            ("trailing_nbsp_is_content", "\n    hello\u{00A0}\n", "hello\u{00A0}"),
            (
                "unshared_nbsp_only_line_is_content",
                "\n    hello\n    \u{00A0}\n    world\n",
                "hello\n\u{00A0}\nworld",
            ),
            ("single_line_preserves_boundary_whitespace", "  hello  ", "  hello  "),
            (
                "strips_indent_and_delimiter_line_breaks",
                "\n        line one\n        line two\n    ",
                "line one\nline two",
            ),
            (
                "keeps_relative_indent",
                "\n    header\n        bullet\n    footer\n",
                "header\n    bullet\nfooter",
            ),
            ("keeps_trailing_escaped_newline_inline", r"a\n", r"a\n"),
            ("keeps_trailing_escaped_newline_multiline", "\n    a\\n\n", "a\\n"),
            ("discards_blank_line_before_closer", "\n    a\n    b\n\n    ", "a\nb"),
            ("discards_leading_and_trailing_blank_content_lines", "\n\n    a\n\n", "a"),
            ("keeps_trailing_spaces_inside_content", "\n    a  \n    b\n", "a  \nb"),
            ("discards_trailing_spaces_at_end_of_body", "\n    a\n    b    \n", "a\nb"),
            ("empties_whitespace_only_lines", "\n    a\n     \n    b\n", "a\n\nb"),
            ("escape_does_not_count_as_indentation", "\n  a\n  \\tb\n", "a\n\\tb"),
            ("normalizes_crlf", "\r\n    a\r\n    b\r\n", "a\nb"),
            (
                "basic_dedent",
                "\n            hello\n            world\n            ",
                "hello\nworld",
            ),
            (
                "mixed_indentation",
                "\n            first line\n                indented line\n            back to first level\n        ",
                "first line\n    indented line\nback to first level",
            ),
            ("empty_lines", &empty_lines_input, "line1\n\n\nline2"),
            ("no_indentation", "hello\nworld", "hello\nworld"),
            (
                "different_line_starts",
                "\n            def function():\n                # comment\n                print(\"hello\")\n            ",
                "def function():\n    # comment\n    print(\"hello\")",
            ),
            ("tabs_and_spaces", "\n    mixed\n\t\tindentation", "    mixed\n\t\tindentation"),
            ("single_line_preserves_indentation", "    single line", "    single line"),
        ];

        for &(name, input, expected) in cases {
            assert_eq!(dedent_backtick(input), expected, "case `{name}`");
        }
    }
}
