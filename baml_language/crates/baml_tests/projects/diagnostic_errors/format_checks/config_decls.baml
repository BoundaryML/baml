// Testing all the formatter cases for test declarations

// ===== Test declaration =====
function TestTarget() -> string {
    `Hello`
}

test "BasicTest" {
    TestTarget()
}

// ===== Trivia on test declaration (line comments) =====
// 1 test keyword leading
test // 2 test keyword trailing
// 3 name leading
"TriviaTest" // 4 name trailing
// 5 open brace leading
{ // 6 open brace trailing
    // 7 body leading
    TestTarget() // 8 body trailing
// 9 close brace leading
} // 10 close brace trailing

// ===== Trivia on test declaration (block comments) =====
/* 1 test keyword leading */
test /* 2 test keyword trailing */
/* 3 name leading */
"TriviaTestBlock" /* 4 name trailing */
/* 5 open brace leading */
{ /* 6 open brace trailing */
    /* 7 body leading */
    TestTarget() /* 8 body trailing */
/* 9 close brace leading */
} /* 10 close brace trailing */
