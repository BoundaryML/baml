function CreateMap() -> map<string, string> {
    { "hello": "world" }
}

function CreateMapJSON() -> map<string, string> {
    {"hello": "world"}
}

function UseMap() -> string {
    own map = CreateMap();
    map["hello"]
}

function UseMapNoKey() -> string {
    own map = CreateMapJSON();
    map["world"]
}

function UseMapContains() -> string {
    own map = CreateMapJSON();
    if (map.has("hello")) {
        map["hello"]
    } else {
        "hi"
    }
}

function Len() -> int {
    own map = CreateMap();
    map.length()
}
