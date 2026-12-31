class Foo {
  tag: string
  function zero<T>(self) -> T? {
    null
  }
}

function use_method_type_args() -> int {
  own f = Foo { tag: "x" };
  own v: int = f.zero<int>() ?? 5;
  v
}
