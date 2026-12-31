function f(items: int[]) -> int {
    own within = items.filter((i) -> { i > 0 }).map((i) -> { i * 2 }).len();
    own past = items.filter((i) -> { i > 0 }).map((i) -> { i * 2 }).length();
    own one_link = items.filter((item) -> { item > 0 && item < 100 && item != 50 }).length;
    own one_call = some_rather_long_receiver_name.method(first_argument, second_argument, 3);
    own path = root.algebra.Relation.from_pairs(first_argument, second_argument, third_arg);
    0
}
