// Demonstrates every way BAML casts / narrows out of `unknown` (and interfaces)
// today, and proves that narrowing hands back the EXACT SAME mutable heap object.
//
// Run with:
//   baml run --file docs/mutability/examples/unknown-casting-demo.baml main

interface Named {
    function get_name(self) -> string throws never;
}

class Order {
    id: string,
    items: string[],

    implements Named {
        function get_name(self) -> string throws never {
            self.id
        }
    }
}

class Box<T> {
    value: T,
}

// Generic cast out of `unknown`: works with erased generics because BAML carries
// reified runtime `reflect.Type` witnesses into `match`.
function try_cast<T>(u: unknown) -> T? {
    match (u) {
        let x: T => x,
        _ => null,
    }
}

function demo_match_narrowing(u: unknown) -> string {
    match (u) {
        let o: Order => {
            o.items.push("via-match");
            `matched Order(${o.id}), items=${o.items}`
        },
        let xs: int[] => `matched int[] of len ${xs.length()}`,
        _ => "matched fallback",
    }
}

function demo_if_let_narrowing(u: unknown) -> string {
    if let o: Order = u {
        o.items.push("via-if-let");
        return `if-let Order(${o.id}), items=${o.items}`;
    }
    return "if-let did not match";
}

function demo_let_else_narrowing(u: unknown) -> string {
    let o: Order = u else {
        return "let-else did not match";
    };
    o.items.push("via-let-else");
    return `let-else Order(${o.id}), items=${o.items}`;
}

function demo_is_narrowing(u: unknown) -> string {
    if (u is Order) {
        u.items.push("via-is");
        return `is Order(${u.id}), items=${u.items}`;
    }
    return "is did not match";
}

function demo_generic_and_assert_cast(u: unknown) -> string {
    // 1. User-defined generic cast using `match (u) { let x: T => x, _ => null }`
    let maybe_order = try_cast<Order>(u);
    if let o: Order = maybe_order {
        o.items.push("via-try_cast<Order>");
    }

    // 2. Stdlib `assert.is_type<T>(u)` (panics on mismatch, returns `T` on match)
    let forced = assert.is_type<Order>(u);
    forced.items.push("via-assert.is_type<Order>");
    return `after generic casts: items=${forced.items}`;
}

function demo_container_and_parametric_tags(order: Order) -> string {
    // Reified container tags: `Order[]` matches `Order[]` and rejects `string[]`
    let orders: Order[] = [order];
    let u_list: unknown = orders;

    let wrong_list = match (u_list) {
        string[] => "BAD: matched string[]",
        let xs: Order[] => {
            xs[0].items.push("via-Order[]-cast");
            `matched Order[] (len=${xs.length()})`
        },
        _ => "fallback",
    };

    // Reified generic class type args: `Box<Order>` matches `Box<Order>`, rejects `Box<string>`
    let boxed: Box<Order> = Box { value: order };
    let u_box: unknown = boxed;

    let box_res = match (u_box) {
        Box<string> => "BAD: matched Box<string>",
        let b: Box<Order> => {
            b.value.items.push("via-Box<Order>-cast");
            `matched Box<Order>(${b.value.id})`
        },
        _ => "fallback",
    };

    return `${wrong_list}; ${box_res}`;
}

function demo_interface_downcast(n: Named) -> string {
    // Same hatch via an existential interface: `Named` -> `Order`
    if let o: Order = n {
        o.items.push("via-interface-downcast");
        return `downcast Named -> Order(${o.id})`;
    }
    return "interface downcast failed";
}

function main() -> string {
    let original = Order {
        id: "ord_1",
        items: ["initial"],
    };
    let u: unknown = original;

    let r1 = demo_match_narrowing(u);
    let r2 = demo_if_let_narrowing(u);
    let r3 = demo_let_else_narrowing(u);
    let r4 = demo_is_narrowing(u);
    let r5 = demo_generic_and_assert_cast(u);
    let r6 = demo_container_and_parametric_tags(original);
    let r7 = demo_interface_downcast(original);
    let r8 = demo_match_narrowing([1, 2, 3]);

    // Notice `original.items` accumulated EVERY mutation from all casts above:
    // casting out of `unknown` (or `Named`) never copies — it hands back the same
    // underlying heap object.
    return `
        1. match:      ${r1}
        2. if let:     ${r2}
        3. let else:   ${r3}
        4. is:         ${r4}
        5. generic:    ${r5}
        6. containers: ${r6}
        7. interface:  ${r7}
        8. int[]:      ${r8}
        ---
        original.items = ${original.items}
    `;
}
