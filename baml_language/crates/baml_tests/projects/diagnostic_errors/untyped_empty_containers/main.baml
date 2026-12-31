function fail() -> never throws string {
    throw "boom"
}

function catch_array() -> null {
    own values = fail() catch (e) {
        string => []
    };
    for (own value in values) {
        log.info(value)
    }
    null
}

function bare_array() -> null {
    own values = [];
    null
}

function bare_map() -> null {
    own values = {};
    null
}

function bare_map_constructor() -> null {
    own values = map {  };
    null
}

function contextual_types_are_enough() -> null {
    own array: int[] = [];
    own object_map: map<string, int> = {};
    own constructor_map: map<string, int> = map {  };
    null
}
