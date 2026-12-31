// alias qualifiers behave as their targets in static position
class AqBox {
    y: int

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            AqBox { y: 99 }
        }
    }
}
type AqInner = AqBox
type AqOuter = AqInner
function aq_from_json() -> int throws baml.json.ParseError | baml.json.DecodeError {
    own j = baml.json.parse("{}")
    own b = AqOuter.from_json(j)
     // ^ user.AqBox
    b.y
}
class AqMake {
    n: int

    function make(seed: int) -> AqMake throws never {
        AqMake { n: seed }
    }
}
type AqMaker = AqMake
function aq_static() -> int throws never {
    own m = AqMaker.make(7)
     // ^ user.AqMake
    m.n
}
