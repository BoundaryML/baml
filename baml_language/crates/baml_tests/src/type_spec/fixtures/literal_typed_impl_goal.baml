// Literal-typed impl goals
//
// A value of a literal type can be used as an interface its concrete type
// implements: `1` is an `int`, and `int` implements `LiGoal<int>`.
interface LiGoal<T> {
    function tag(self) -> string throws never
}

implements LiGoal<int> for int {
    function tag(self) -> string throws never {
        "int"
    }
}

function li_child() -> string throws never {
    let child: LiGoal<int> = 1;
     // ^^^^^ user.LiGoal<int>
    child.tag()
}
