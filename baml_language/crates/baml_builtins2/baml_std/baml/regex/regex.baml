class Group {
    text: string,
    start: int,
    end: int,
}

class Match {
    text: string,
    start: int,
    end: int,
    groups: Group?[],
    named: map<string, Group?>,
}

enum ErrorKind {
    Syntax,
    Unsupported,
    TooLarge,
}

class Error {
    kind: ErrorKind,
    message: string,
    pattern: string,
    span_start: int?,
    span_end: int?,
}

rust "std_regex" class Regex {
    //rust:allow_object_writes
    rust function has_match(self, haystack: string) -> bool throws never

    //rust:allow_object_writes
    rust function match_once(self, haystack: string) -> Match? throws never

    //rust:allow_object_writes
    rust function match_all(self, haystack: string) -> Match[] throws never

    //rust:allow_object_writes
    rust function match_full(self, haystack: string) -> Match? throws never

    //rust:allow_object_writes
    rust function split(self, haystack: string) -> string[] throws never

    //rust:allow_object_writes
    rust function _replace_template(self, haystack: string, template: string) -> string throws never

    //rust:allow_object_writes
    rust function _replace_all_template(self, haystack: string, template: string) -> string
        throws never
}

function new(pattern: string, backtracking: bool = false) -> Regex throws Error {
    _compile(pattern, backtracking)
}

//rust:allow_object_writes
rust "std_regex" function _compile(pattern: string, backtracking: bool) -> Regex throws Error

rust "std_regex" function escape(literal: string) -> string throws never

function _replace(
    haystack: string,
    search: string | Regex,
    replacement: string,
    all: bool,
) -> string throws never {
    match (search) {
        string => {
            if (all) {
                haystack._replace_all_literal(search, replacement)
            } else {
                haystack._replace_literal(search, replacement)
            }
        },
        Regex => {
            if (all) {
                search._replace_all_template(haystack, replacement)
            } else {
                search._replace_template(haystack, replacement)
            }
        },
    }
}

function _replace_literal_with<E>(
    haystack: string,
    search: string,
    f: (Match) -> string throws E,
    all: bool,
) -> string throws E {
    let length = haystack.length();
    let width = search.length();
    let pieces: string[] = [];
    let pos = 0;
    let scanning = true;
    while (scanning && pos <= length) {
        match (_index_of_from(haystack, search, pos)) {
            null => {
                scanning = false;
            },
            let at: int => {
                pieces.push(haystack.slice(pos, at));
                pieces.push(f(_literal_match(search, at)));
                pieces.push(if (width == 0) {
                    haystack.slice(at, at + 1)
                } else {
                    ""
                });
                pos = if (width == 0) { at + 1 } else { at + width };
                scanning = all;
            },
        }
    }
    pieces.push(haystack.slice(pos, length));
    pieces.join("")
}

function _replace_pattern_with<E>(
    haystack: string,
    search: Regex,
    f: (Match) -> string throws E,
    all: bool,
) -> string throws E {
    let matches: Match[] = if (all) {
        search.match_all(haystack)
    } else {
        match (search.match_once(haystack)) {
            null => [],
            let first: Match => [first],
        }
    };
    let pieces: string[] = [];
    let pos = 0;
    for (let m in matches) {
        pieces.push(haystack.slice(pos, m.start));
        pieces.push(f(m));
        pos = m.end;
    }
    pieces.push(haystack.slice(pos, haystack.length()));
    pieces.join("")
}

function _literal_match(text: string, start: int) -> Match throws never {
    let end = start + text.length();
    Match {
        text: text,
        start: start,
        end: end,
        groups: [
            Group {
                text: text,
                start: start,
                end: end,
            },
        ],
        named: {},
    }
}

rust "std_regex" function _index_of_from(haystack: string, search: string, start: int) -> int?
    throws never
