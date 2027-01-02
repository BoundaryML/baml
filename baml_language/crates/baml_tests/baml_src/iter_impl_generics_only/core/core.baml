// Iterator protocol and concrete sources for the native BAML iterator tests.
// The tests live one namespace up, in `user.iter_impl_generics_only`, so they exercise qualified
// generic interface types across nested namespaces.

class Done {}

interface Iterable<T, E> {
  function iter(own self) -> Iterator<T, E> throws never
}

interface Iterator<T, E> requires Iterable<T, E> {
  function next(mut self) -> T | Done throws E

  function map<R, E2>(own self, own fn: (T) -> R throws E2) -> Iterator<R, E | E2> throws never {
    Map<T, R, E, E2> { iter: self, func: fn }
  }

  function filter<E2>(own self, own predicate: (T) -> bool throws E2) -> Iterator<T, E | E2> throws never {
    Filter<T, E, E2> { iter: self, predicate: predicate }
  }

  function filter_map<R, E2>(own self, own fn: (T) -> R? throws E2) -> Iterator<R, E | E2> throws never {
    FilterMap<T, R, E, E2> { iter: self, func: fn }
  }

  function flat_map<R, E2, E3>(own self, own fn: (T) -> Iterable<R, E3> throws E2) -> Iterator<R, E | E2 | E3> throws never {
    FlatMap<T, R, E, E2, E3> { iter: self, func: fn, inner: Done {} }
  }

  function step_by(own self, n: int) -> Iterator<T, E> throws never {
    StepBy<T, E> { iter: self, n: n, first: true }
  }

  function chain(own self, own other: Iterator<T, E>) -> Iterator<T, E> throws never {
    Chain<T, E> { iter: self, other: other, first_done: false }
  }

  function peekable(own self) -> Peekable<T, E> throws never {
    Peekable<T, E> { iter: self, buffer: [] }
  }

  function collect(mut self) -> T[] throws E {
    own r: T[] = [];
    while (true) {
      match (own self.next()) {
        Done => { break; },
        own x: T => r.push(own x),
      }
    }
    r
  }

  function reduce<A, E2>(mut self, fn: (A, T) -> A throws E2, own initial: A) -> A throws E | E2 {
    own acc: A = initial;
    while (true) {
      match (own self.next()) {
        Done => { break; },
        own x: T => { acc = fn(acc, x); },
      }
    }
    acc
  }

  function count(mut self) -> int throws E {
    own n: int = 0;
    while (true) {
      match (self.next()) {
        Done => { break; },
        borrow _: T => { n += 1; },
      }
    }
    n
  }

  function some<E2>(mut self, predicate: (T) -> bool throws E2) -> bool throws E | E2 {
    while (true) {
      match (self.next()) {
        Done => { break; },
        borrow x: T => {
          if (predicate(x)) {
            return true;
          }
        },
      }
    }
    false
  }

  function every<E2>(mut self, predicate: (T) -> bool throws E2) -> bool throws E | E2 {
    while (true) {
      match (self.next()) {
        Done => { break; },
        borrow x: T => {
          if (!predicate(x)) {
            return false;
          }
        },
      }
    }
    true
  }

  function find<E2>(mut self, predicate: (T) -> bool throws E2) -> T? throws E | E2 {
    while (true) {
      match (own self.next()) {
        Done => { break; },
        own x: T => {
          if (predicate(x)) {
            return x;
          }
        },
      }
    }
    null
  }
}

function flatten<R, E, E3>(own src: Iterator<Iterable<R, E3>, E>) -> Iterator<R, E | E3> throws never {
  Flatten<R, E, E3> { iter: src, inner: Done {} }
}

class ArrayIterator<T> {
  mut arr: T[]

  function new(own arr: T[]) -> ArrayIterator<T> throws never {
    ArrayIterator<T> { arr: arr }
  }

  implements Iterable<T, never> {
    function iter(own self) -> Iterator<T, never> throws never { self }
  }

  implements Iterator<T, never> {
    function next(mut self) -> T | Done throws never {
      match (own self.arr.shift()) {
        null => Done {},
        own item: T => item,
      }
    }
  }
}

class Range {
  mut i: int
  max: int
  step: int

  function new(min: int, max: int, step: int = 1) -> Range throws never {
    Range { i: min, max: max, step: step }
  }

  implements Iterable<int, never> {
    function iter(own self) -> Iterator<int, never> throws never { self }
  }

  implements Iterator<int, never> {
    function next(mut self) -> int | Done throws never {
      if (self.i < self.max) {
        own cur = self.i;
        self.i += self.step;
        cur
      } else {
        Done {}
      }
    }
  }
}

class Repeat<T extends baml.Clone> {
  value: T
  mut count: int

  function new(own value: T, count: int = -1) -> Repeat<T> throws never {
    Repeat<T> { value: value, count: count }
  }

  implements Iterable<T, never> {
    function iter(own self) -> Iterator<T, never> throws never { self }
  }

  implements Iterator<T, never> {
    function next(mut self) -> T | Done throws never {
      if (self.count < 0) {
        self.value.clone()
      } else if (self.count > 0) {
        self.count -= 1;
        self.value.clone()
      } else {
        Done {}
      }
    }
  }
}

interface OutOfBodyValue<T> {
  function get(self) -> T throws never
}

class OutOfBodyBox<T> {
  value: T

  function new(own value: T) -> OutOfBodyBox<T> throws never {
    OutOfBodyBox<T> { value: value }
  }
}

implements<T extends baml.Clone> OutOfBodyValue<T> for OutOfBodyBox<T> {
  function get(self) -> T {
    self.value.clone()
  }
}

class Map<T, R, E, E2> {
  mut iter: Iterator<T, E>
  func: (T) -> R throws E2

  implements Iterable<R, E | E2> {
    function iter(own self) -> Iterator<R, E | E2> throws never { self }
  }

  implements Iterator<R, E | E2> {
    function next(mut self) -> R | Done throws E | E2 {
      match (self.iter.next()) {
        Done => Done {},
        borrow x: T => (self.func)(x),
      }
    }
  }
}

class Filter<T, E, E2> {
  mut iter: Iterator<T, E>
  predicate: (T) -> bool throws E2

  implements Iterable<T, E | E2> {
    function iter(own self) -> Iterator<T, E | E2> throws never { self }
  }

  implements Iterator<T, E | E2> {
    function next(mut self) -> T | Done throws E | E2 {
      while (true) {
        match (own self.iter.next()) {
          Done => { return Done {}; },
          own x: T => {
            if ((self.predicate)(x)) {
              return x;
            }
          },
        }
      }
      Done {}
    }
  }
}

class FilterMap<T, R, E, E2> {
  mut iter: Iterator<T, E>
  func: (T) -> R? throws E2

  implements Iterable<R, E | E2> {
    function iter(own self) -> Iterator<R, E | E2> throws never { self }
  }

  implements Iterator<R, E | E2> {
    function next(mut self) -> R | Done throws E | E2 {
      while (true) {
        match (self.iter.next()) {
          Done => { return Done {}; },
          borrow x: T => {
            match (own (self.func)(x)) {
              null => {},
              own y: R => { return y; },
            }
          },
        }
      }
      Done {}
    }
  }
}

class FlatMap<T, R, E, E2, E3> {
  mut iter: Iterator<T, E>
  func: (T) -> Iterable<R, E3> throws E2
  mut inner: Iterator<R, E3> | Done

  implements Iterable<R, E | E2 | E3> {
    function iter(own self) -> Iterator<R, E | E2 | E3> throws never { self }
  }

  implements Iterator<R, E | E2 | E3> {
    function next(mut self) -> R | Done throws E | E2 | E3 {
      while (true) {
        own reset_inner = false;
        own next_inner: (Iterator<R, E3> | Done)? = null;
        match (borrow mut self.inner) {
          borrow mut cur: Iterator<R, E3> => {
            match (own cur.next()) {
              Done => { reset_inner = true; },
              own y: R => { return y; },
            }
          },
          Done => {
            match (self.iter.next()) {
              Done => { return Done {}; },
              borrow x: T => {
                next_inner = (self.func)(x).iter();
              },
            }
          },
        }
        if (reset_inner) {
          self.inner = Done {};
        } else if own it: Iterator<R, E3> | Done = next_inner {
          self.inner = it;
        }
      }
      Done {}
    }
  }
}

class Flatten<R, E, E3> {
  mut iter: Iterator<Iterable<R, E3>, E>
  mut inner: Iterator<R, E3> | Done

  implements Iterable<R, E | E3> {
    function iter(own self) -> Iterator<R, E | E3> throws never { self }
  }

  implements Iterator<R, E | E3> {
    function next(mut self) -> R | Done throws E | E3 {
      while (true) {
        own reset_inner = false;
        own next_inner: (Iterator<R, E3> | Done)? = null;
        match (borrow mut self.inner) {
          borrow mut cur: Iterator<R, E3> => {
            match (own cur.next()) {
              Done => { reset_inner = true; },
              own y: R => { return y; },
            }
          },
          Done => {
            match (own self.iter.next()) {
              Done => { return Done {}; },
              own x: Iterable<R, E3> => {
                next_inner = x.iter();
              },
            }
          },
        }
        if (reset_inner) {
          self.inner = Done {};
        } else if own it: Iterator<R, E3> | Done = next_inner {
          self.inner = it;
        }
      }
      Done {}
    }
  }
}

class Peekable<T, E> {
  mut iter: Iterator<T, E>
  mut buffer: (T | Done)[]

  function peek(mut self) -> T | Done lends { self.buffer } throws E {
    if (self.buffer.length() == 0) {
      own v = self.iter.next();
      self.buffer.push(own v);
    }
    lend self.buffer[0]
  }

  implements Iterable<T, E> {
    function iter(own self) -> Iterator<T, E> throws never { self }
  }

  implements Iterator<T, E> {
    function next(mut self) -> T | Done throws E {
      if (self.buffer.length() > 0) {
        return self.buffer.pop() ?? Done {};
      }
      self.iter.next()
    }
  }
}

class StepBy<T, E> {
  mut iter: Iterator<T, E>
  n: int
  mut first: bool

  implements Iterable<T, E> {
    function iter(own self) -> Iterator<T, E> throws never { self }
  }

  implements Iterator<T, E> {
    function next(mut self) -> T | Done throws E {
      if (self.first) {
        self.first = false;
        return self.iter.next();
      }
      for (own i = 0; i < self.n - 1; i += 1) {
        match (self.iter.next()) {
          Done => { return Done {}; },
          borrow _: T => {},
        }
      }
      self.iter.next()
    }
  }
}

class Chain<T, E> {
  mut iter: Iterator<T, E>
  mut other: Iterator<T, E>
  mut first_done: bool

  implements Iterable<T, E> {
    function iter(own self) -> Iterator<T, E> throws never { self }
  }

  implements Iterator<T, E> {
    function next(mut self) -> T | Done throws E {
      if (!self.first_done) {
        match (own self.iter.next()) {
          Done => { self.first_done = true; },
          own x: T => { return x; },
        }
      }
      self.other.next()
    }
  }
}
