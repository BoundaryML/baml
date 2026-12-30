// fmt: line_width=60
class Person {
    /// A documentation line that is far longer than sixty columns on its own.
    @alias("n")
    @description("the name")
    name: string
}

enum Status {
    /// A documentation line that is far longer than sixty columns on its own.
    @alias("u")
    Unsupported /*c*/
}
