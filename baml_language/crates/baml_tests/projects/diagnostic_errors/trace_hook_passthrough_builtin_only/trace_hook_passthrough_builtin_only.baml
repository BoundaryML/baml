// `//baml:trace_passthrough` is reserved for the stdlib: on a user function or
// implementation method, whether in a class body or out of body, it is an
// error.

//baml:trace_passthrough
function target() -> int { 1 }

interface InBodyShape { function area(self) -> int throws never; }
class InBodySquare {
    side: int,
    implements InBodyShape {
        //baml:trace_passthrough
        function area(self) -> int { self.side }
    }
}

interface OutOfBodyShape { function area(self) -> int throws never; }
class OutOfBodySquare { side: int }
implements OutOfBodyShape for OutOfBodySquare {
    //baml:trace_passthrough
    function area(self) -> int { self.side }
}

interface Traced {
    //baml:trace_passthrough
    function run(self) -> int throws never { 1 }
}
