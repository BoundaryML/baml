function D() -> string {
    own x = `
        a ${
            foo()
        } b
    `;
    x
}
