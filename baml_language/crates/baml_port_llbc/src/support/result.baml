/// `Result<T, E>` where it is a value rather than a thrown error.
class Ok<T> {
  value T
}

class Err<E> {
  error E
}
