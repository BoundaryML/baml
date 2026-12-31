function f() -> int {
    consume(0, /* before spawn */ spawn {
        own x = 1;
        x
    } /* after spawn */, /* after comma */)
}
