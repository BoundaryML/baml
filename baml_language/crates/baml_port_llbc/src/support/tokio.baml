/// `tokio::task::JoinError`: how a task ended that gave no value.
class JoinError {
  /// What the task panicked with; `baml.panics.Cancelled` when it was
  /// aborted.
  panic baml.panics.Panic

  function is_cancelled(self) -> bool {
    self.panic is baml.panics.Cancelled
  }

  function is_panic(self) -> bool {
    !self.is_cancelled()
  }

  /// What the task panicked with, when that is a message.
  function message(self) -> string {
    match (self.panic) {
      let p: baml.panics.UserPanic => p.message,
      _ => "",
    }
  }

  /// `{:?}`. BAML's tasks have no number, so it shows none.
  function debug(self) -> string {
    if (self.is_cancelled()) {
      "JoinError::Cancelled"
    } else {
      `JoinError::Panic(${debug_str(self.message())}, ...)`
    }
  }

  implements baml.ToString {
    function to_string(self) -> string {
      if (self.is_cancelled()) {
        "task was cancelled"
      } else {
        `task panicked with message ${debug_str(self.message())}`
      }
    }
  }
}

/// `tokio::time::error::Elapsed`.
class Elapsed {
  implements baml.ToString {
    function to_string(self) -> string {
      "deadline has elapsed"
    }
  }
}

/// A `JoinHandle`: a task that runs whether or not anything awaits it, and
/// that outlives the task that started it.
class Task<T> {
  task baml.future.Future<T, never>

  /// `.await`.
  function run(self) -> root.Ok<T> | root.Err<JoinError> {
    match ((await baml.future.all_settled<T, never>([self.task]))[0]) {
      let s: baml.future.Success<T> => root.Ok<T> { value: s.value },
      let p: baml.future.Panicked => root.Err<JoinError> { error: JoinError { panic: p.panic } },
    }
  }

  function abort(self) -> void {
    self.task.cancel();
  }

  function is_finished(self) -> bool {
    self.task.is_settled()
  }
}

/// `tokio::spawn`, and `spawn_blocking` of the future that runs a closure.
function spawned<T>(f: Future<T>) -> Task<T> {
  Task<T> { task: spawn with baml.spawn.Root.new() { f.run() } }
}

function yield_now() -> Future<null> {
  sleep(baml.time.Duration.from_nanoseconds(0))
}

function sleep(delay: baml.time.Duration) -> Future<null> {
  future<null>(() -> { baml.sys.sleep(delay) })
}

function sleep_until(deadline: baml.time.Instant) -> Future<null> {
  future<null>(() -> { baml.sys.sleep(deadline - baml.time.Instant.now()) })
}

/// `tokio::time::timeout`: `f` races a timer, and the one that loses stops.
function timeout<T>(limit: baml.time.Duration, f: Future<T>) -> Future<root.Ok<T> | root.Err<Elapsed>> {
  future<root.Ok<T> | root.Err<Elapsed>>(() -> {
    let work: baml.future.Future<root.Ok<T> | root.Err<Elapsed>, never> = spawn {
      root.Ok<T> { value: f.run() }
    };
    let timer: baml.future.Future<root.Ok<T> | root.Err<Elapsed>, never> = spawn {
      baml.sys.sleep(limit);
      root.Err<Elapsed> { error: Elapsed {} }
    };
    await baml.future.race<root.Ok<T> | root.Err<Elapsed>, never>([work, timer])
  })
}

function timeout_at<T>(deadline: baml.time.Instant, f: Future<T>) -> Future<root.Ok<T> | root.Err<Elapsed>> {
  timeout<T>(deadline - baml.time.Instant.now(), f)
}
