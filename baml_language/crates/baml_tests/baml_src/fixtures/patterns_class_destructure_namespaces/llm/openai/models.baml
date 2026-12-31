class Response {
    text: string
    score: int
}

class Box<T> {
    value: T
}

class Outer<T> {
    inner: Box<T>
}

function DestructureBareInNamespace(response: Response) -> int {
    own Response { score } = response;
    score
}
