// Push-driven element inference in isolation (S11): the function returns
// void, so nothing back-propagates into the empty list's element var -
// only `xs.push(1)`'s argument bound resolves it.
function f() -> void {
    own xs = [];
    xs.push(1);
    own ys = xs;
     // ^^ int[]
    ys;
}
