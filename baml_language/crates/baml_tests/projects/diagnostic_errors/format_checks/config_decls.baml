// Testing all the formatter cases for declarations that are just a config block
// as well as any special cases inside the config block

// ===== Retry policy =====
retry_policy BasicRetry {
    max_retries 3
}

// ===== Retry policy with many settings =====
retry_policy FullRetry {
    max_retries 5
    backoff_multiplier 2.0
    initial_delay_ms 1000
}

// ===== Retry policy with long name exceeding limit =====
retry_policy ThisIsAnExtremelyLongRetryPolicyNameThatDefinitelyExceedsTheDefaultLineLimitOfOneHundredCols {
    max_retries 10
    backoff_multiplier 3.0
    initial_delay_ms 5000
}

// ===== Trivia on retry policy (line comments) =====
// 1 keyword leading
retry_policy // 2 keyword trailing
// 3 name leading
TriviaRetry // 4 name trailing
// 5 open brace leading
{ // 6 open brace trailing
    // 7 first item leading
    max_retries // 8 key trailing
    // 9 value leading
    3 // 10 value trailing
// 11 close brace leading
} // 12 close brace trailing

// ===== Trivia on retry policy (block comments) =====
/* 1 keyword leading */
retry_policy /* 2 keyword trailing */
/* 3 name leading */
TriviaRetryBlock /* 4 name trailing */
/* 5 open brace leading */
{ /* 6 open brace trailing */
    /* 7 first item leading */
    max_retries /* 8 key trailing */
    /* 9 value leading */
    3 /* 10 value trailing */
/* 11 close brace leading */
} /* 12 close brace trailing */

// ===== Test declaration =====
function TestTarget() -> string {
    client: BasicClient
    prompt: `Hello`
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

retry_policy R {
    max_retries 1
}

retry_policy    ExtraWhitespaceRetry    {
    max_retries    3
}
