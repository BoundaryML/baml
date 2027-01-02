// A binding annotated with a union whose members are the same type under
// different alias names binds that one type, so its fields and methods are
// reachable from the binding.

class AubBox<T> {
    value: T
}

class AubPoint {
    x: int
}

type AubBoxA = AubBox<int>
type AubBoxB = AubBox<int>
type AubEitherBox = AubBoxA | AubBoxB
type AubPointTwice = AubPoint | AubPoint
type AubIntsTwice = int[] | int[]

function aub_sum_boxes(xs: AubBox<int>[]) -> int {
    own total = 0;
    for (borrow each: AubEitherBox in xs) {
        total = total + each.value;
    }
    total
}

function aub_sum_points(xs: AubPoint[]) -> int {
    own total = 0;
    for (borrow each: AubPointTwice in xs) {
        total = total + each.x;
    }
    total
}

function aub_match_box(b: AubBox<int>) -> int {
    match (b) {
        borrow each: AubEitherBox => each.value,
    }
}

function aub_match_point(p: AubPoint) -> int {
    match (p) {
        borrow each: AubPointTwice => each.x,
    }
}

function aub_match_list(xs: int[]) -> int {
    match (xs) {
        borrow each: AubIntsTwice => each.length(),
    }
}

function aub_tuple(pair: (AubEitherBox, AubPointTwice)) -> int {
    borrow (borrow b: AubEitherBox, borrow p: AubPointTwice) = pair;
    b.value + p.x
}

test "for_binding_annotated_with_a_union_of_aliases_of_one_class" {
    assert.equal(aub_sum_boxes([AubBox<int> { value: 1 }, AubBox<int> { value: 2 }]), 3);
    assert.equal(aub_sum_points([AubPoint { x: 3 }, AubPoint { x: 4 }]), 7)
}

test "match_binding_annotated_with_a_union_of_aliases_of_one_type" {
    assert.equal(aub_match_box(AubBox<int> { value: 5 }), 5);
    assert.equal(aub_match_point(AubPoint { x: 6 }), 6);
    assert.equal(aub_match_list([1, 2, 3]), 3)
}

test "tuple_binding_annotated_with_unions_of_aliases_of_one_class" {
    assert.equal(aub_tuple((AubBox<int> { value: 7 }, AubPoint { x: 3 })), 10)
}
