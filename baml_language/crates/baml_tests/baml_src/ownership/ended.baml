// What the `drop`s in `ends.baml` leave behind. The tests run at the same time,
// so each one uses a hundred numbers of its own.

class Ended {
    mut ids: int[],
}

global ENDED = Ended { ids: [] };

function note(id: int) -> void throws never {
    ENDED.ids.push(id);
}

/// The numbers from `first` to `first + 99` that were noted so far, in order,
/// without `first`.
function ended(first: int) -> int[] {
    ENDED.ids
        .filter((id) -> { id >= first && id < first + 100 })
        .map((id) -> { id - first })
}

global KEPT: A[] = [];

function keep_for_later(own a: A) -> void throws never {
    KEPT.push(a);
}

function kept_ids() -> int[] {
    KEPT.map((a) -> { a.id })
}
