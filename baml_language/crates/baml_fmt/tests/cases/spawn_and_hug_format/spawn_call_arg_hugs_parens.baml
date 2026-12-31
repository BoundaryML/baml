function f(calls: int[]) -> int[] {
    own futures: baml.future.Future<int, null>[] = [];
    for (own c in calls) {
        futures
            .push(
                spawn {
            compute_something_with(c, "a long string to push this past the line width limit!")
        },
            );
    }
    await baml.future.all(futures)
}
