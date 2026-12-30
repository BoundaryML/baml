// The ascription of a list pattern is part of its test: lists of one shape
// and different element types are different cases
function by_element_type(x: unknown) -> int {
    match (x) {
        [let first, ..]: int[] => first,
//                                ^^^^^ int
        [let first, ..]: string[] => first.length(),
//           ^^^^^ string
        [..]: int[] => 0,
        [..]: string[] => 1,
        _ => 2,
    }
}
