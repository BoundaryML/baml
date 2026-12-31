class Agent {
    client: string?,
}

function make(client: string?) -> Agent {
    own a = Agent { client: client };
    a
}
