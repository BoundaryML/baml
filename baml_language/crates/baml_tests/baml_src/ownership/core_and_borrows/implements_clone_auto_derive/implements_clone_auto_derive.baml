class Tag {
    mut label: string,
    implements baml.Clone {}
}

class Note {
    id: int,
    mut tag: Tag,
    mut scores: int[],
    implements baml.Clone {}
}

function dup<T extends baml.Clone>(x: T) -> T throws never {
    x.clone()
}

function clone_any(v: Note | int) -> string throws never {
    match (v) {
        borrow c: baml.Clone => {
            match (c.clone()) {
                borrow n: Note => n.tag.label + ":" + n.scores.length().to_string(),
                _ => "other",
            }
        },
    }
}

function run_case() -> string throws never {
    own a = Note {
        id: 1,
        tag: Tag { label: "orig" },
        scores: [10, 20],
    };
    own b = a.clone();
    b.tag.label = "changed";
    b.scores.push(30);

    own c = dup(a);
    c.tag.label = "poly";

    own d = clone_any(a);

    a.tag.label
        + ":"
        + a.scores.length().to_string()
        + "|"
        + b.tag.label
        + ":"
        + b.scores.length().to_string()
        + "|"
        + c.tag.label
        + ":"
        + c.scores.length().to_string()
        + "|"
        + d
}

test "implements clone auto derive" {
    assert.equal(run_case(), "orig:2|changed:3|poly:2|orig:2")
}
