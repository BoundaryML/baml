const MARKS: int[] = [];

function mark() -> int {
    MARKS.push(1);
    MARKS.length()
}

/// `mark` is in this namespace, and `note` at the root.
macro function traced(f: baml.ast.Function) -> baml.ast.Item[] {
    let body = f.body;
    [
        f.with_body(quote {
            root.note(`mark ${mark()}`);
            $body
        }),
    ]
}
