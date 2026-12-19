use regex::Regex;

pub struct GlobPattern {
    re: Regex,
    negated: bool,
    target: MatchTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchTarget {
    Relative,
    DotRelative,
    Absolute,
}

impl GlobPattern {
    pub fn new(pattern: &str) -> Result<Self, String> {
        let inner = pattern.strip_prefix('!').unwrap_or(pattern);
        let target = if is_absolute(inner) {
            MatchTarget::Absolute
        } else if inner.starts_with("./") {
            MatchTarget::DotRelative
        } else {
            MatchTarget::Relative
        };
        let (re, negated) = glob_to_regex(pattern)?;
        Ok(Self {
            re,
            negated,
            target,
        })
    }

    pub fn target(&self) -> MatchTarget {
        self.target
    }

    pub fn is_match(&self, path: &str) -> bool {
        let matched = self.re.is_match(path);
        if self.negated { !matched } else { matched }
    }

    pub fn is_match_entry(&self, rel: &str, abs: &str) -> bool {
        let dot_rel;
        let path = match self.target {
            MatchTarget::Relative => rel,
            MatchTarget::DotRelative => {
                dot_rel = format!("./{rel}");
                &dot_rel
            }
            MatchTarget::Absolute => abs,
        };
        let matched = self.re.is_match(path);
        if self.negated { !matched } else { matched }
    }
}

fn is_absolute(pattern: &str) -> bool {
    if pattern.starts_with('/') {
        return true;
    }
    let b = pattern.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

fn glob_to_regex(glob: &str) -> Result<(Regex, bool), String> {
    let (negated, glob) = if let Some(rest) = glob.strip_prefix('!') {
        (true, rest)
    } else {
        (false, glob)
    };

    let mut re = String::from("^");
    let bytes = glob.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                let ch = bytes[i + 1] as char;
                re.push_str(&regex::escape(&ch.to_string()));
                i += 2;
            }
            b'*' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                if i < bytes.len() && bytes[i] == b'/' {
                    re.push_str("(?:.*/)?");
                    i += 1;
                } else {
                    re.push_str(".*");
                }
            }
            b'*' => {
                re.push_str("[^/]*");
                i += 1;
            }
            b'?' => {
                re.push_str("[^/]");
                i += 1;
            }
            b'[' => {
                let start = i;
                i += 1;
                let mut class = String::from("[");
                if i < bytes.len() && (bytes[i] == b'^' || bytes[i] == b'!') {
                    class.push('^');
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b']' {
                    class.push(']');
                    i += 1;
                }
                while i < bytes.len() && bytes[i] != b']' {
                    class.push(bytes[i] as char);
                    i += 1;
                }
                if i < bytes.len() {
                    class.push(']');
                    i += 1;
                    re.push_str(&class);
                } else {
                    re.push_str(&regex::escape(
                        String::from_utf8_lossy(&bytes[start..]).as_ref(),
                    ));
                }
            }
            b'{' => {
                if let Some((alts, next)) = parse_brace_alternation(bytes, i + 1) {
                    re.push_str(&alts);
                    i = next;
                } else {
                    re.push_str("\\{");
                    i += 1;
                }
            }
            ch => {
                let c = ch as char;
                push_regex_literal(&mut re, c);
                i += 1;
            }
        }
    }
    re.push('$');

    let regex = Regex::new(&re).map_err(|e| format!("Invalid glob pattern '{glob}': {e}"))?;
    Ok((regex, negated))
}

fn parse_brace_alternation(bytes: &[u8], mut i: usize) -> Option<(String, usize)> {
    let mut alts = String::from("(?:");
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                push_regex_literal(&mut alts, bytes[i + 1] as char);
                i += 2;
            }
            b'{' => {
                let (nested, next) = parse_brace_alternation(bytes, i + 1)?;
                alts.push_str(&nested);
                i = next;
            }
            b'}' => {
                alts.push(')');
                return Some((alts, i + 1));
            }
            b',' => {
                alts.push('|');
                i += 1;
            }
            ch => {
                push_regex_literal(&mut alts, ch as char);
                i += 1;
            }
        }
    }
    None
}

fn push_regex_literal(re: &mut String, c: char) {
    if ".+^${}()|[]\\".contains(c) {
        re.push('\\');
    }
    re.push(c);
}

#[cfg(test)]
mod tests {
    use super::GlobPattern;

    #[test]
    fn star_matches_file() {
        let g = GlobPattern::new("*.txt").unwrap();
        assert!(g.is_match("hello.txt"));
        assert!(!g.is_match("hello.rs"));
        assert!(!g.is_match("dir/hello.txt"));
    }

    #[test]
    fn double_star_crosses_separator() {
        let g = GlobPattern::new("**/*.ts").unwrap();
        assert!(g.is_match("src/index.ts"));
        assert!(g.is_match("src/deep/file.ts"));
        assert!(!g.is_match("src/index.rs"));
    }

    #[test]
    fn double_star_slash_preserves_separator_boundary() {
        let g = GlobPattern::new("foo/**/bar").unwrap();
        assert!(g.is_match("foo/bar"));
        assert!(g.is_match("foo/a/bar"));
        assert!(g.is_match("foo/a/b/bar"));
        assert!(!g.is_match("foo/xbar"));
    }

    #[test]
    fn question_mark() {
        let g = GlobPattern::new("file?.txt").unwrap();
        assert!(g.is_match("fileA.txt"));
        assert!(!g.is_match("file.txt"));
        assert!(!g.is_match("fileAB.txt"));
    }

    #[test]
    fn nested_alternation() {
        let g = GlobPattern::new("{a,{b,c}}.txt").unwrap();
        assert!(g.is_match("a.txt"));
        assert!(g.is_match("b.txt"));
        assert!(g.is_match("c.txt"));
        assert!(!g.is_match("d.txt"));
    }

    #[test]
    fn classify_target_by_pattern_shape() {
        use super::MatchTarget;
        assert_eq!(
            GlobPattern::new("*.ts").unwrap().target(),
            MatchTarget::Relative
        );
        assert_eq!(
            GlobPattern::new("foo/bar.ts").unwrap().target(),
            MatchTarget::Relative
        );
        assert_eq!(
            GlobPattern::new("./*.ts").unwrap().target(),
            MatchTarget::DotRelative
        );
        assert_eq!(
            GlobPattern::new("/abs/*.ts").unwrap().target(),
            MatchTarget::Absolute
        );
        assert_eq!(
            GlobPattern::new("!*.ts").unwrap().target(),
            MatchTarget::Relative
        );
        assert_eq!(
            GlobPattern::new("!./*.ts").unwrap().target(),
            MatchTarget::DotRelative
        );
        assert_eq!(
            GlobPattern::new("!/abs/*.ts").unwrap().target(),
            MatchTarget::Absolute
        );
        assert_eq!(
            GlobPattern::new("C:/Users/foo/**/*.txt").unwrap().target(),
            MatchTarget::Absolute
        );
        assert_eq!(
            GlobPattern::new("z:/tmp/file").unwrap().target(),
            MatchTarget::Absolute
        );
        assert_eq!(
            GlobPattern::new("!C:/abs/*.ts").unwrap().target(),
            MatchTarget::Absolute
        );
        assert_eq!(
            GlobPattern::new("C:foo").unwrap().target(),
            MatchTarget::Relative
        );
        assert_eq!(
            GlobPattern::new("1:/foo").unwrap().target(),
            MatchTarget::Relative
        );
    }

    #[test]
    fn match_entry_absolute_handles_windows_drive_letter() {
        let g = GlobPattern::new("C:/scan/**/*.txt").unwrap();
        assert!(g.is_match_entry("file.txt", "C:/scan/file.txt"));
        assert!(g.is_match_entry("sub/file.txt", "C:/scan/sub/file.txt"));
        assert!(!g.is_match_entry("file.rs", "C:/scan/file.rs"));
    }

    #[test]
    fn match_entry_picks_relative_form_for_plain_pattern() {
        let g = GlobPattern::new(".*").unwrap();
        assert!(!g.is_match_entry("regular.txt", "/scan/regular.txt"));
        assert!(g.is_match_entry(".hidden", "/scan/.hidden"));
    }

    #[test]
    fn match_entry_dot_relative_uses_dot_form() {
        let g = GlobPattern::new("./*.txt").unwrap();
        assert!(g.is_match_entry("foo.txt", "/scan/foo.txt"));
        assert!(!g.is_match_entry("foo.rs", "/scan/foo.rs"));
    }

    #[test]
    fn match_entry_absolute_uses_abs_form() {
        let g = GlobPattern::new("/scan/*.txt").unwrap();
        assert!(g.is_match_entry("foo.txt", "/scan/foo.txt"));
        assert!(!g.is_match_entry("foo.txt", "/other/foo.txt"));
    }
}
