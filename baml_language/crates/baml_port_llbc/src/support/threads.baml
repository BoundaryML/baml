/// What a `Mutex` or an `RwLock` guards, with the semaphore that has one
/// permit for whoever writes it, or for all who read it together.
class Lock<T> {
  value T
  writer baml.sync.Semaphore
  readers int
  /// The readers' permit, while there are any.
  shared baml.sync.Permit?

  function new(value: T) -> Lock<T> {
    let writer = baml.sync.Semaphore.new(1) catch (e) {
      baml.errors.InvalidArgument => baml.sys.panic("a semaphore with one permit"),
    };
    Lock<T> { value: value, writer: writer, readers: 0, shared: null }
  }

  function write(self) -> Guard<T> {
    Guard<T> { of: self, permit: self.writer.acquire() }
  }

  /// The first reader waits for the writer, and the others for the first.
  function read(self) -> Guard<T> {
    baml.sync.atomic(self, () -> {
      if (self.readers == 0) {
        self.shared = self.writer.acquire();
      }
      self.readers += 1;
    });
    Guard<T> { of: self, permit: null }
  }
}

/// `Mutex::new` and `RwLock::new`.
function lock<T>(value: T) -> Lock<T> {
  Lock<T>.new(value)
}

/// The guard of a `Lock`. Its permit is `null` for a reader. Dropping it
/// calls `close`, as for all classes here that do something when dropped.
class Guard<T> {
  of Lock<T>
  permit baml.sync.Permit?

  function close(self) -> void {
    let permit = self.permit;
    if (permit != null) {
      permit.release();
      return;
    }
    let lock = self.of;
    baml.sync.atomic(lock, () -> {
      lock.readers -= 1;
      if (lock.readers == 0) {
        lock.shared?.release();
        lock.shared = null;
      }
    });
  }
}

/// `std::sync::PoisonError`. A lock is never poisoned: a thread that panics
/// with its guard ends the program, or keeps the lock.
class PoisonError<G> {
  guard G
}

/// A thread, which is a task.
class JoinHandle<T> {
  task baml.future.Future<T, never>
  /// Whether `join` has reported how it ended.
  joined bool

  /// `Err` holds the panic that ended the thread.
  function join(self) -> root.Ok<T> | root.Err<unknown> {
    self.joined = true;
    match ((await baml.future.all_settled<T, never>([self.task]))[0]) {
      let s: baml.future.Success<T> => root.Ok<T> { value: s.value },
      let p: baml.future.Panicked => root.Err<unknown> { error: p.panic },
    }
  }
}

function thread_spawn<T>(f: () -> T throws never) -> JoinHandle<T> {
  JoinHandle<T> { task: spawn { f() }, joined: false }
}

/// `std::thread::Scope`.
class Scope {
  /// For each thread, what waits for it, and gives whether it panicked
  /// with nothing to `join` it.
  ends (() -> bool throws never)[]

  function start<T>(self, f: () -> T throws never) -> JoinHandle<T> {
    let thread = thread_spawn<T>(f);
    self.ends.push(() -> {
      !thread.joined && thread.join() is root.Err<unknown>
    });
    thread
  }
}

/// `std::thread::scope`, which returns when all threads of the scope have.
function thread_scope<T>(f: (Scope) -> T throws never) -> T {
  let scope = Scope { ends: [] };
  let value = f(scope);
  let failed = false;
  while let ended: (() -> bool throws never) = scope.ends.shift() {
    failed = ended() || failed;
  }
  if (failed) {
    baml.sys.panic("a scoped thread panicked");
  }
  value
}

/// A channel of `std::sync::mpsc`.
class Channel<T> {
  items root.Some<T>[]
  senders int
  open bool
  /// The receiver waits for a second permit, which releasing `passed` gives.
  gate baml.sync.Semaphore
  passed baml.sync.Permit

  /// Gives up the only permit: the receiver has something to look at.
  function wake(self) -> void {
    self.passed.release();
  }

  function receive(self) -> root.Some<T>? {
    while (true) {
      let item = baml.sync.atomic(self, () -> {
        let item = self.items.shift();
        if (item == null && self.senders == 0) { Closed {} } else { item }
      });
      match (item) {
        let item: root.Some<T> => { return item; },
        Closed => { return null; },
        null => { self.passed = self.gate.acquire(); },
      }
    }
  }
}

class Closed {}

class Sender<T> {
  channel Channel<T>

  function new(channel: Channel<T>) -> Sender<T> {
    baml.sync.atomic(channel, () -> { channel.senders += 1; });
    Sender<T> { channel: channel }
  }

  /// `clone`.
  function another(self) -> Sender<T> {
    Sender<T>.new(self.channel)
  }

  function send(self, item: T) -> root.Ok<null> | root.Err<SendError<T>> {
    let channel = self.channel;
    baml.sync.atomic(channel, () -> {
      if (!channel.open) {
        return root.Err<SendError<T>> { error: SendError<T> { item: item } };
      }
      channel.items.push(root.Some<T> { value: item });
      channel.wake();
      root.Ok<null> { value: null }
    })
  }

  function close(self) -> void {
    let channel = self.channel;
    baml.sync.atomic(channel, () -> {
      channel.senders -= 1;
      channel.wake();
    });
  }
}

class SendError<T> {
  item T
}

/// All senders are dropped.
class RecvError {}

class Receiver<T> {
  channel Channel<T>

  function recv(self) -> root.Ok<T> | root.Err<RecvError> {
    match (self.channel.receive()) {
      let item: root.Some<T> => root.Ok<T> { value: item.value },
      null => root.Err<RecvError> { error: RecvError {} },
    }
  }

  /// What comes until all senders are dropped.
  function iter(self) -> baml.iter.Iterator<Item = T> {
    generated<T>(() -> { self.channel.receive()?.value })
  }

  function close(self) -> void {
    self.channel.open = false;
  }
}

function channel<T>() -> (Sender<T>, Receiver<T>) {
  let gate = baml.sync.Semaphore.new(1) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("a semaphore with one permit"),
  };
  let channel = Channel<T> {
    items: [],
    senders: 0,
    open: true,
    gate: gate,
    passed: gate.acquire(),
  };
  (Sender<T>.new(channel), Receiver<T> { channel: channel })
}
