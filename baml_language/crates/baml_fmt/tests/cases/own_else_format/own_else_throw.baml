class NoMatch {
}

function f(r: int | string) -> int throws NoMatch {
    own n: int = r else {
        throw NoMatch {};
    };
    n
}
