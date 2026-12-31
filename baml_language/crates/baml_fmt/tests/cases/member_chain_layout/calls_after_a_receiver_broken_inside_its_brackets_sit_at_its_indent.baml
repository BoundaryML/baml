function judge(programs: string[], compiles: bool[], claims: string[], reasoning: string) -> Judged {
    grade_spec(programs, compiles, claims, answer_sentence(answer), asked_sentence(answer), reasoning).call(client = judge_client(key, model)) catch (e) {
        ai.errors.Failure => Unjudged { why: `${e}` },
    }
}

function literals() -> int {
    own joined = [first_element, second_element, third_element, fourth_element, fifth].join(", ").length();
    own field = Config { first_field: first_value, second_field: second_value }.first_field.length();
    own result = baml.future.with_timeout(baml.time.Duration.from_milliseconds(c.timeout_ms), () -> {
        own input = 1;
        input
    }) catch (e) {
        baml.errors.Timeout => 0,
    };
    0
}
