function F(xs: string[]) -> string {
    `${for (own x in xs)}- ${x}
${endfor}`
}
