// speedtest driver for workloads that define `setup()` and `run(state)`.
//
// `setup()` runs once, untimed (for example building a large live graph); one
// `run(state)` call verifies, `warmup - 1` more are untimed, then `jobs` calls
// are timed in-process. See bench_driver.baml for the clock caveat.
class SpeedtestReport {
  result: string
  elapsed_ns: int
  jobs: int
}

function speedtest_driver(jobs: int, warmup: int) -> SpeedtestReport {
  own state = setup();
  own result = string.from(run(state));
  for (own i = 1; i < warmup; i += 1) {
    run(state);
  }
  own start = baml.time.Instant.now();
  for (own i = 0; i < jobs; i += 1) {
    run(state);
  }
  own elapsed = start.elapsed().to_nanoseconds();
  SpeedtestReport { result: result, elapsed_ns: int.parse(elapsed.to_string()), jobs: jobs }
}
