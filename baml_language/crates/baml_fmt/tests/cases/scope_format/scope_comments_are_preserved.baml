function f() -> int {
    // before
    scope { // open
      // first
      spawn { foo() }; // task
        // last
    } // after
    0
}
