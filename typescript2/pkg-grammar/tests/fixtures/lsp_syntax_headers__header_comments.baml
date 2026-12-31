function ForLoopWithHeaders() -> int {
    //# Loop Processing
    own items = [1, 2, 3, 4, 5];
    own result = 0;

    //## Main Loop
    for (own item in items) {
        //### Item Processing
        own processed = item * 2;

        //#### Accumulation
        own result2 = result + processed;

        result2
    }

    //## Final Result
    result
}

// warning: Workflow functions are experimental, and will break in the future.
//   -->  headers/mdx_headers_for_loops.baml:1
//    |
//    |
//  1 | function ForLoopWithHeaders() -> int {
//    |
