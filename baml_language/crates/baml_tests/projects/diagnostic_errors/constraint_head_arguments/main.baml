// What an interface is applied to must satisfy the bounds the interface
// declares, also where the interface is itself a constraint: a generic bound, a
// `requires` target, an associated type's bound. An associated type's default
// is judged like any other written type. One error for each mistake.

interface Named {
    function name(self) -> string throws never
}

interface Conv<T extends Named> {
    function conv(self) -> T throws never
}

interface Source {
    type Item extends Named

    function get(self) -> Self.Item throws never
}

class Box<T extends Named> {
    value: T
}

type ConvAlias<T extends Named> = Conv<T>

class BoundOnClass<T extends Conv<int>> {
    value: T
}

type BoundOnAlias<T extends Conv<int>> = T[]

interface BoundOnInterface<T extends Conv<int>> {
    function m(self) -> T throws never
}

function bound_on_function<T extends Conv<int>>(t: T) -> null { null }

function nested_argument<T extends Conv<Box<int>>>(t: T) -> null { null }

function pinned<T extends Source<Item = int>>(t: T) -> null { null }

function through_alias<T extends ConvAlias<int>>(t: T) -> null { null }

interface RequiresArgument requires Conv<int> {
    function m(self) -> int throws never
}

interface RequiresPin requires Source<Item = int> {
    function m(self) -> int throws never
}

interface Members {
    type Bounded extends Conv<int>
    type Defaulted = Box<int>
}

// No error: every argument implements `Named`, one through its own bound.
interface Valid<T extends Named> requires Conv<T>, Source<Item = T> {
    type Bounded extends Conv<T>
    type Defaulted = Box<T>
}

function valid<T extends Named, U extends Conv<T>>(t: T, u: U) -> null { null }
