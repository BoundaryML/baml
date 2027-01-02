class Item {
    mut name: string,
    mut price: int,
}

class Cart {
    mut items: Item[],
    customer: string,
}

class Writer {
    mut list: int[],
    mut at: int,
}

class Zip<A, B> {
    first: A,
    mut curr: B,
}

function replace_list(mut xs: int[]) -> void throws never {
    xs = [42, 43];
}

function run_case() -> string throws never {
    // 1. Zero-indirection MutPlaceAlias direct reassignment: `r = [9]`
    own prices = [1, 2];
    {
        borrow mut r = prices;
        r = [9];
    }
    own s1 = prices.length().to_string() + ":" + prices[0].to_string();

    // 2. Zero-indirection MutPlaceAlias indexed element + structural array destructure
    own cart = Cart {
        items: [
            Item {
                name: "Pen",
                price: 1,
            },
            Item {
                name: "Book",
                price: 5,
            },
            Item {
                name: "Mug",
                price: 8,
            },
        ],
        customer: "Ada",
    };
    {
        borrow mut item = cart.items[0];
        item.name = "Lamp";
    }
    match (borrow mut cart.items) {
        borrow [borrow mut first, .., borrow mut last] => {
            first.price = 10;
            last.name = "Cup";
        },
        _ => {},
    }
    own s2 = cart.items[0].name + ":" + cart.items[0].price.to_string() + ":" + cart.items[2].name;

    // 3. Structural class MutPlaceAlias destructure
    own z = Zip<int, int> {
        first: 100,
        curr: 5,
    };
    {
        borrow Zip<int, int> {
            first,
            curr: borrow mut curr,
        } = z;
        curr += first;
    }
    own s3 = z.curr.to_string();

    // 4. Owned `mut` field inside `borrow mut` struct: `Writer { list: own tmp, at: 0 }`
    {
        own tmp = [1, 2];
        borrow mut writer = Writer {
            list: own tmp,
            at: 0,
        };
        writer.list = [7, 8];
        writer.at = writer.list[0] + writer.list[1];
        prices = [writer.list[0], writer.list[1]];
    }
    own s4 =
        prices.length().to_string() + ":" + prices[0].to_string() + ":" + prices[1].to_string();

    // 5. Reassigned `mut` parameter via SlotRef
    replace_list(mut prices);
    own s5 = prices[0].to_string() + ":" + prices[1].to_string();

    s1 + "|" + s2 + "|" + s3 + "|" + s4 + "|" + s5
}

test "own borrow mut place alias and slot ref" {
    assert.equal(run_case(), "1:9|Lamp:10:Cup|105|2:7:8|42:43")
}
