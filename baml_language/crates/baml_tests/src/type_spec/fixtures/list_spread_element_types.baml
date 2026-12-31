// A spread in a list literal (`[a, ...xs]`) contributes its operand's
// ELEMENT type exactly as a plain element of that type would: joined with
// the other elements when the literal synthesizes, checked against the
// expected element when the literal has an expectation.
//
// The literal is a fresh list that the operand's elements are copied into,
// so it never aliases the operand. That is why `[...dogs]` may be an
// `LsAnimal[]` although `LsDog[]` is not one (spec: Variance - generics on
// lists are invariant): the check is `LsDog <: LsAnimal`, element by
// element, never `LsDog[] <: LsAnimal[]`.
interface LsAnimal {
    function name(self) -> string throws never
}

class LsDog {
    tag: string

    implements LsAnimal {
        function name(self) -> string throws never {
            self.tag
        }
    }
}

class LsCat {
    tag: string

    implements LsAnimal {
        function name(self) -> string throws never {
            self.tag
        }
    }
}

type LsInts = int[]
type LsNest = LsNest[]

// No expectation: the literal's element type is the join of what every
// element and every spread operand contributes.
function synthesized(xs: int[], names: string[], ys: LsInts, dogs: LsDog[]) -> int throws never {
    own a = [...xs];
     // ^ int[]
    own b = [0, ...xs, 3];
     // ^ int[]
    own c = [...xs, ...names];
     // ^ (int | string)[]
    own d = [...ys, 1];
     // ^ int[]
    own e = [...dogs];
     // ^ user.LsDog[]
    own f = [...dogs, LsCat { tag: "c" }];
     // ^ (user.LsCat | user.LsDog)[]
    own g = [...[1, 2], ...[...xs]];
     // ^ int[]
    own h = [[...xs], ...[names]];
     // ^ (int[] | string[])[]
    0
}

// An operand's element type is taken as declared: a literal element type is
// not widened by the spread itself, and joins as any element of that type.
function literal_elements(tags: ("a" | "b")[]) -> int throws never {
    own same = [...tags];
     // ^^^^ ("a" | "b")[]
    own joined = [...tags, "c"];
     // ^^^^^^ string[]
    own pinned: ("a" | "b" | "c")[] = [...tags, "c"];
     // ^^^^^^ ("a" | "b" | "c")[]
    0
}

// With an expectation, the literal IS the expected list type and each
// operand's element type is checked against the expected element.
function expected(dogs: LsDog[], xs: int[]) -> int throws never {
    own animals: LsAnimal[] = [...dogs];
     // ^^^^^^^ user.LsAnimal[]
    own fresh = [...dogs];
    own animals2: LsAnimal[] = [LsCat { tag: "c" }, ...fresh];
     // ^^^^^^^^ user.LsAnimal[]
    own wide: (int | string)[] = [...xs, "s"];
     // ^^^^ (int | string)[]
    own optional: int?[] = [...xs, null];
     // ^^^^^^^^ (int | null)[]
    own j: baml.json.json = [...xs, null];
     // ^ baml.json.json
    own unknowns: unknown[] = [...xs, ...dogs];
     // ^^^^^^^^ unknown[]
    0
}

// The operand itself is still an invariant list: only a spread copies.
function operand_stays_invariant(dogs: LsDog[]) -> LsAnimal[] throws never {
    own aliased: LsAnimal[] = dogs;
    //                        ^^^^ mismatch: expected user.LsAnimal[], got user.LsDog[]
    [...dogs]
}

// An operand whose elements do not fit the expected element is a mismatch
// at the operand, between the element types.
function element_mismatch(names: string[], dogs: LsDog[]) -> int[] throws never {
    own cats: LsCat[] = [...dogs];
    //                      ^^^^ mismatch: expected user.LsCat, got user.LsDog
    own tags: ("a" | "b")[] = [...names];
    //                            ^^^^^ mismatch: expected "a" | "b", got string
    [1, ...names]
    //     ^^^^^ mismatch: expected int, got string
}

// An alias of a list type is a list type; a recursive alias exposes its
// root (`LsNest` is `LsNest[]`).
function aliases(ys: LsInts, n: LsNest) -> int throws never {
    own a = [...ys];
     // ^ int[]
    own b = [...n];
     // ^ user.LsNest[]
    own c: LsNest = [...n, []];
     // ^ user.LsNest
    0
}

// A type parameter is an ordinary element type.
function generic<T>(xs: T[], x: T) -> T[] throws never {
    own out = [x, ...xs];
     // ^^^ T[]
    out
}

// An empty literal operand has a fresh element variable, solved from its
// siblings or from the expectation like any other open element.
function open_operands() -> int throws never {
    own a = [...[], 1];
     // ^ int[]
    own b: string[] = [...[]];
     // ^ string[]
    0
}

// Flow narrowing gives the operand its list type.
function narrowed(xs: int[]?) -> int[] throws never {
    if (xs != null) {
        own a = [...xs];
         // ^ int[]
        return a;
    }
    own b = [...(xs ?? [])];
     // ^ int[]
    b
}

// The operand's throws propagate as any subexpression's do.
function fails() -> int[] throws string {
    throw "no"
}

function propagates() -> int[] {
    own out = [0, ...fails()];
     // ^^^ int[]
    out
}

function diverges() -> never throws string {
    throw "never"
}

// `never` has no values: a diverging operand contributes nothing.
function never_operand() -> int[] throws string {
    own out = [1, ...diverges()];
     // ^^^ int[]
    out
}
