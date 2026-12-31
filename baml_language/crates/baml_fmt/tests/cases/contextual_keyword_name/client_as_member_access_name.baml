class Agent {
    client: string?,
}

function f(a: Agent) -> string? {
    own c = a.client;
    c
}
