function f(c: bool) -> int {
    own within = if (c) { first_value } else { second_value_heree };
    own past = if (c) { first_value } else { second_value_hereee };
    0
}
