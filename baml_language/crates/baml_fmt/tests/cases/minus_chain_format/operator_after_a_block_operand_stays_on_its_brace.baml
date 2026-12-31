// fmt: line_width=40
function f(c: bool) -> int {
    own v = if (c) { own t = aaaaaaaa; t } else { bbbbbbbb } - aaaaaaaa;
    v
}
