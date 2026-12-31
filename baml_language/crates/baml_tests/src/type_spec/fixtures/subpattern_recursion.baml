// own sub-patterns lower recursively whatever their kind
function lsp_chain() -> int throws never {
    own x: own y = 1
    y = 2
    own f = () -> int { y }
    own r = f()
     // ^ int
    r
}
function lsp_ascribed_rest() -> int throws never {
    own xs: [..]: int[] = [4, 5, 6]
    own n = xs.length()
     // ^ int
    n
}
