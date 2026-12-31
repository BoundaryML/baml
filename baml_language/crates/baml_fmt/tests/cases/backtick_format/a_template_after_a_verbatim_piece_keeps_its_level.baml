function f(c: bool, name: string) -> string {
    own s = `
        ${if c}yes${endif}
        a
    ` + `
        second
    `;
    own t = /* multi
    line */ `
        tpl
    `;
    own u = "multi
line" + `
    tpl
`;
    own v = f(`
        ${if c}yes${endif}
    `) + f(`
        hugged
    `);
    s
}
