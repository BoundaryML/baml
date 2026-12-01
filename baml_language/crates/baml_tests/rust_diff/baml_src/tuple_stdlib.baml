function TupleStdlibEntries() -> (int, int[])[] {
    let values: map<int, int[]> = { 1: [10] };
    values.entries().collect()
}

function TupleStdlib() -> void {
    let values: int?[] = [3, null, 1, null, 2];
    let indexed = values.enumerate().collect();
    let zipped = values.zip(["a", "b", "c"]);
    let (let left, let right) = baml.iter.unzip(zipped);
    let partitioned = values.iter().partition((x: int?) -> bool { x != null });
    let mapped = baml.Map.from_entries(values.enumerate());
    let entries = mapped.entries().collect();
    let escaped = TupleStdlibEntries();
    await spawn {
        escaped[0].1.push(20);
    };
    let original = [10];
    let shared: map<string, int[]> = {};
    shared.set("key", original);
    let extracted = shared.entries().collect()[0].1;
    let worker = spawn {
        extracted.push(20);
    };
    let from_get: int[] = shared.get("key") else {
        return;
    };
    from_get.push(30);
    await worker;
    original.sort();
    values.sort_by_key((x: int?) -> int { x ?? 0 });
    baml.io.println(
        `${indexed}:${left}:${right}:${partitioned}:${entries}:${escaped}:${values}:${original}`,
    );
    baml.io.println(
        `${reflect.Type.of_value(entries[0]) == reflect.Type.of<(int, int?)>()}`,
    );
    baml.io.println(`${baml.Map.from_entries(mapped).entries().collect()}`);
    baml.io.println(
        `${mapped.keys().take(2).collect()}:${mapped.values().take(2).collect()}`,
    );
}
