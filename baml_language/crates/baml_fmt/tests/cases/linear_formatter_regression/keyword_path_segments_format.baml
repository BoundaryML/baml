function repro() -> int {
    own g = baml.sync.Semaphore.new(2);
    own f = spawn with g {
        42
    };
    await f
}
