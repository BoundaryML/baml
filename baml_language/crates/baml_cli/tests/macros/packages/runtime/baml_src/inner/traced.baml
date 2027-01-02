const MARKS: baml.sync.Mutex<int[]> = baml.sync.Mutex.new<int[]>([]);

function mark() -> int {
    MARKS.with((mut marks) -> {
        marks.push(1);
        marks.length()
    })
}

/// `mark` is in this namespace, and `note` at the root.
macro function traced(f: ast.Function) -> ast.Item[] {
    let body = f.body.clone();
    [
        f.with_body(quote {
            root.note(`mark ${mark()}`);
            $body
        }),
    ]
}
