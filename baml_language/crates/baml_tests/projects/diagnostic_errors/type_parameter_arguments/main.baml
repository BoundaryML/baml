// A type parameter and `Self` take no type arguments and no `Name = Type`
// pins. Each function below makes one mistake and gets one error.

function param<T>(t: T<int>) -> int {
    0
}

function returned<T>(t: T) -> T<int> {
    t
}

function pin<T>(t: T<Item = int>) -> int {
    0
}

function let_annotation<T>(t: T) -> int {
    let same: T<int> = t
    0
}

class Holder<T> {
    value: T<int>

    function self_argument(self) -> Self<int> {
        self
    }

    function self_pin(self) -> Self<Item = int> {
        self
    }
}

interface Copies {
    function copy(self) -> Self<int> throws never
}

// No error: the names without arguments.
function plain<T>(t: T) -> T {
    t
}
