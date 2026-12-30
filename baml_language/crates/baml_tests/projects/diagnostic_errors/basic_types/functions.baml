function GetUser(id: int) -> User {
    `Get user ${id}`
}

function GetStatus() -> Status {
    `Get status`
}

// Test direct type usage without alias
function GetMixedList() -> (int | string)[] {
    `Get mixed list`
}

function GetMixedMap() -> map<string, int | string> {
    `Get mixed map`
}
