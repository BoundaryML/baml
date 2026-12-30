// Two impls of one interface for `Box<..>` whose blanket impl's bound the other
// impl's type does not satisfy: no overlap, so a call must reach the specific
// impl, whichever is written first, on a known and on an unknown receiver. Only
// a class value is a `reflect.AnyClass`, and an interface value does not itself
// implement its interface.

interface BoundedMarker {
    function m(self) -> int throws never {
        1
    }
}

class BoundedN {
    x: int,
    implements BoundedMarker {}
}

class BoundedBox<T> {
    v: T,
}

interface ClassFirst {
    function which(self) -> string throws never;
}

implement<T extends reflect.AnyClass> ClassFirst for BoundedBox<T> {
    function which(self) -> string throws never {
        "blanket"
    }
}

implement ClassFirst for BoundedBox<int> {
    function which(self) -> string throws never {
        "specific"
    }
}

function class_first_unknown(value: ClassFirst) -> string throws never {
    value.which()
}

function class_first() -> string[] throws never {
    let own: ClassFirst = BoundedBox<int> { v: 1 };
    let blanket: ClassFirst = BoundedBox<BoundedN> {
        v: BoundedN { x: 1 },
    };
    [
        own.which(),
        class_first_unknown(own),
        blanket.which(),
        class_first_unknown(blanket),
    ]
}

test "class first: the impl whose bound holds is called" {
    assert.equal(class_first(), [
        "specific",
        "specific",
        "blanket",
        "blanket",
    ])
}

interface ClassLast {
    function which(self) -> string throws never;
}

implement ClassLast for BoundedBox<int> {
    function which(self) -> string throws never {
        "specific"
    }
}

implement<T extends reflect.AnyClass> ClassLast for BoundedBox<T> {
    function which(self) -> string throws never {
        "blanket"
    }
}

function class_last_unknown(value: ClassLast) -> string throws never {
    value.which()
}

function class_last() -> string[] throws never {
    let own: ClassLast = BoundedBox<int> { v: 1 };
    let blanket: ClassLast = BoundedBox<BoundedN> {
        v: BoundedN { x: 1 },
    };
    [
        own.which(),
        class_last_unknown(own),
        blanket.which(),
        class_last_unknown(blanket),
    ]
}

test "class last: the impl whose bound holds is called" {
    assert.equal(class_last(), ["specific", "specific", "blanket", "blanket"])
}

interface MarkerFirst {
    function which(self) -> string throws never;
}

implement<T extends BoundedMarker> MarkerFirst for BoundedBox<T> {
    function which(self) -> string throws never {
        "blanket"
    }
}

implement MarkerFirst for BoundedBox<BoundedMarker> {
    function which(self) -> string throws never {
        "specific"
    }
}

function marker_first_unknown(value: MarkerFirst) -> string throws never {
    value.which()
}

function marker_first() -> string[] throws never {
    let marker: BoundedMarker = BoundedN { x: 1 };
    let own: MarkerFirst = BoundedBox<BoundedMarker> { v: marker };
    let blanket: MarkerFirst = BoundedBox<BoundedN> {
        v: BoundedN { x: 1 },
    };
    [
        own.which(),
        marker_first_unknown(own),
        blanket.which(),
        marker_first_unknown(blanket),
    ]
}

test "marker first: the impl whose bound holds is called" {
    assert.equal(marker_first(), [
        "specific",
        "specific",
        "blanket",
        "blanket",
    ])
}

interface MarkerLast {
    function which(self) -> string throws never;
}

implement MarkerLast for BoundedBox<BoundedMarker> {
    function which(self) -> string throws never {
        "specific"
    }
}

implement<T extends BoundedMarker> MarkerLast for BoundedBox<T> {
    function which(self) -> string throws never {
        "blanket"
    }
}

function marker_last_unknown(value: MarkerLast) -> string throws never {
    value.which()
}

function marker_last() -> string[] throws never {
    let marker: BoundedMarker = BoundedN { x: 1 };
    let own: MarkerLast = BoundedBox<BoundedMarker> { v: marker };
    let blanket: MarkerLast = BoundedBox<BoundedN> {
        v: BoundedN { x: 1 },
    };
    [
        own.which(),
        marker_last_unknown(own),
        blanket.which(),
        marker_last_unknown(blanket),
    ]
}

test "marker last: the impl whose bound holds is called" {
    assert.equal(marker_last(), [
        "specific",
        "specific",
        "blanket",
        "blanket",
    ])
}
