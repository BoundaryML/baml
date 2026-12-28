/// `Poll::Ready`.
class Ready<T> {
  value T
}

/// `Poll::Pending`.
class Pending {}

/// What a task that waits sleeps on. Wakes that come before it does count as
/// one.
class Waker {
  signal () -> void throws never

  function wake(self) -> void {
    (self.signal)();
  }
}

/// `std::task::Context`.
class Context {
  waker Waker
}

/// A task that polls: `wait` returns once what it has polled woke it.
class Poller {
  /// It waits for a second permit, which releasing `passed` gives.
  gate baml.sync.Semaphore
  passed baml.sync.Permit

  function new() -> Poller {
    let gate = baml.sync.Semaphore.new(1) catch (e) {
      baml.errors.InvalidArgument => baml.sys.panic("a semaphore with one permit"),
    };
    Poller { gate: gate, passed: gate.acquire() }
  }

  function context(self) -> Context {
    Context { waker: Waker { signal: () -> void { self.passed.release(); } } }
  }

  /// What woke it did so after the change it has to see, so a wake while
  /// this ends is no loss: the next poll sees that change.
  function wait(self) -> void {
    self.passed = self.gate.acquire();
  }
}

/// A `Future`. Nothing of it runs before something awaits or polls it.
class Future<T> {
  whole () -> T throws never
  /// What runs it, once something has polled it.
  task baml.future.Future<T, never>?
  /// Whether `task` is done, and which of those that polled it to wake then.
  done bool
  waker Waker?

  /// `.await`.
  function run(self) -> T {
    let task = self.task;
    if (task == null) { (self.whole)() } else { await task }
  }

  function poll(self, cx: Context) -> Ready<T> | Pending {
    let done = baml.sync.atomic(self, () -> {
      self.waker = cx.waker;
      self.done
    });
    let task = self.task;
    if (task == null) {
      self.task = spawn {
        defer { self.finish() }
        (self.whole)()
      };
      Pending {}
    } else if (done) {
      Ready<T> { value: await task }
    } else {
      Pending {}
    }
  }

  function finish(self) -> void {
    let waker = baml.sync.atomic(self, () -> {
      self.done = true;
      self.waker
    });
    waker?.wake();
  }

  /// Dropping one that has not finished stops it.
  function close(self) -> void {
    if (!self.done) {
      self.task?.cancel();
    }
  }
}

/// The future that runs `whole`.
function future<T>(whole: () -> T throws never) -> Future<T> {
  Future<T> { whole: whole, task: null, done: false, waker: null }
}

/// Runs the future that `poll` polls to its end.
function run_polled<T>(poll: (Context) -> Ready<T> | Pending throws never) -> T {
  let poller = Poller.new();
  let cx = poller.context();
  while (true) {
    match (poll(cx)) {
      let ready: Ready<T> => { return ready.value; },
      Pending => poller.wait(),
    }
  }
}

/// The future that `poll` polls.
function polled<T>(poll: (Context) -> Ready<T> | Pending throws never) -> Future<T> {
  future<T>(() -> { run_polled<T>(poll) })
}
