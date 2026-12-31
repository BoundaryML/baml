// What a typed tag on a function must be.

class Route {
  path: string

  implements reflect.Tag {}
  implements reflect.FunctionTag {
    function build_tag(path: string = "/") -> Self throws never {
      Route { path: path }
    }
  }
}

class OnlyClass {
  implements reflect.Tag {}
  implements reflect.ClassTag {
    function build_tag() -> Self throws never {
      OnlyClass {}
    }
  }
}

@Route(path = "/ok")
function Fine(path: string) -> string {
  path
}

@Missing
function UnknownTag() -> int {
  1
}

@OnlyClass
function WrongPosition() -> int {
  1
}

@Route
@Route(path = "/again")
function Duplicate() -> int {
  1
}

@Route(path = 1)
function WrongArgumentType() -> int {
  1
}

@Route(path = param)
function ParameterIsNotInScope(param: string) -> string {
  param
}

function compute() -> string {
  "/computed"
}

@Route(path = compute())
function NotConstant() -> int {
  1
}

// A function's tag does not go on a class.
@Route
class WrongOwner {
  @OnlyClass
  function method(self) -> int {
    1
  }
}
