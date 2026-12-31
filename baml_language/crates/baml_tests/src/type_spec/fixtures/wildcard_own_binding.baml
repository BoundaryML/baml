// A5 (S15 ledger): `own _` wildcard bindings turned out to WORK - the
// ledger's `!error` entries were cascades of `!error` INITIALIZERS
// (`own _ = waiter.cancel()` with Future methods unimplemented).
// Pinned as a regression fixture: the wildcard pattern types from the
// initializer and binds nothing.
function f(flag: bool) -> int throws never {
    own _ = flag;
//      ^ bool
    0
}
