// `self` is a method's receiver. A function that no class, interface or
// `implements` block owns has no receiver type to give it.

function top_level(self) -> int {
    1
}

function top_level_with_others(self, n: int) -> int {
    n
}

class Counter {
    count: int

    function get(self) -> int {
        self.count
    }
}

interface Named {
    function name(self) -> string throws never
}

implements Named for Counter {
    function name(self) -> string throws never {
        "counter"
    }
}
