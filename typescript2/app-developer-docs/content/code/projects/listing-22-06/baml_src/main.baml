// docs:start for
class Usage {
    input: int,
    output: int,
}

function total_tokens(usages: Usage[]) -> int {
    own total = 0;
    for own Usage { input, output } in usages {
        total += input + output;
    }
    total
}
// docs:end for

// docs:start while
class Step {
    name: string,
    next: Step?,
}

function step_names(first: Step?) -> string[] {
    own names: string[] = [];
    own current = first;
    while own Step { name, next } = current {
        names.push(name);
        current = next;
    }
    names
}
// docs:end while

test "loop patterns" {
    assert.equal(total_tokens([Usage { input: 10, output: 2 }, Usage { input: 5, output: 1 }]), 18);
    own plan = Step { name: "search", next: Step { name: "read", next: Step { name: "answer", next: null } } };
    assert.equal(step_names(plan), ["search", "read", "answer"]);
    assert.equal(step_names(null), [])
}
