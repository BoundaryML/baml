//! `lex_dump FILE...`: one JSON line per file,
//! `{"file": ..., "tokens": [[kind, start, end], ...]}`, trivia included.

fn main() {
    for path in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&path).expect("readable file");
        let tokens = baml_syntax::lexer::lex(&text);
        let body: Vec<String> = tokens
            .iter()
            .map(|t| {
                let r = tokens.range(t);
                format!(
                    "[\"{:?}\",{},{}]",
                    tokens.kind(t),
                    u32::from(r.start()),
                    u32::from(r.end())
                )
            })
            .collect();
        println!(
            "{{\"file\":{:?},\"tokens\":[{}]}}",
            path,
            body.join(",")
        );
    }
}
