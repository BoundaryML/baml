global MARKS: int[] = [];

function mark() -> int {
    MARKS.push(1);
    MARKS.length()
}

/// `mark` is in this namespace, and `note` at the root.
macro function traced(f: ast.Function) -> ast.Item[] {
    own body = f.body;
    [
        f.with_body(quote {
            root.note(`mark ${mark()}`);
            $body
        }),
    ]
}
