// A `/// baml:$trace=…` hook or a `//baml:trace_passthrough` directive is an
// attribute of a function definition: on any other declaration or member it
// is an error, as is a second hook on one function or a hook with no path.

function hook() -> trace.Options throws never { trace.timing() }

/// baml:$trace=hook
class Data {
  /// baml:$trace=hook
  value: int,
  /// baml:$trace=hook
  function method(self) -> int { self.value }
}

//baml:trace_passthrough
enum Choice {
  /// baml:$trace=hook
  First,
}

/// baml:$trace=hook
type Alias = int;

/// baml:$trace=hook
interface Shape {
  /// baml:$trace=hook
  function area(self) -> int throws never;
}

/// baml:$trace=hook
global global = 1;

/// baml:$trace=hook
/// baml:$trace=hook
function twice() -> int { 1 }

/// baml:$trace=bad()
function malformed() -> int { 1 }

/// baml:$trace=hook
function fine() -> int { 1 }
