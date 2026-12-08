class JsonFields { payload json, extra json?, items json[] }

function main_test() -> string throws never {
    let a = baml.json.decode<JsonFields>("{\"payload\":7,\"items\":[]}") catch (e) { _ => null };
    let b = baml.json.decode<JsonFields>("{\"items\":[]}") catch (e) {
        baml.json.DecodeError => null
        _ => null
    };
    let ra = if (a == null) { "with payload: failed" } else { "with payload: ok" };
    let rb = if (b == null) { "missing payload: refused" } else { "missing payload: ok (read as null)" };
    ra + " | " + rb
}
