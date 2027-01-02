class Person {
    name: string,
    scores: int[],
}

global APP_TAG = "baml-own";
global COUNTS = [10, 20, 30];

function local_name(name: string) -> string throws never {
    "ownership.reflection_and_dynamic.reflection_lends." + name
}

function run_case() -> string throws reflect.errors.NotFound | reflect.errors.TypeMismatch {
    own p = Person {
        name: "Ada",
        scores: [7, 8],
    };

    // 1. `AnyClass.get<T>("name")` (`lends { self }`)
    own s1 = {
        borrow ac: reflect.AnyClass = p;
        borrow nm = ac.get<string>("name");
        borrow sc = ac.get<int[]>("scores");
        nm + ":" + sc[0].to_string() + "," + sc[1].to_string()
    };

    // 2. `Package.get_global<T>("...")` (`lends {}`)
    own s2 = {
        own pkg = reflect.Package.current();
        borrow tag = pkg.get_global<string>(local_name("APP_TAG"));
        borrow nums = pkg.get_global<int[]>(local_name("COUNTS"));
        tag + ":" + nums.length().to_string() + ":" + nums[2].to_string()
    };

    // `p` is free again once `ac` and its lent fields dropped.
    s1 + "|" + s2 + "|" + p.name
}

test "reflection_lends" {
    assert.equal(run_case(), "Ada:7,8|baml-own:3:30|Ada")
}
