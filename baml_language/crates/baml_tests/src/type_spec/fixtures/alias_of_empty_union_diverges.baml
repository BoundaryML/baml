// No value has a tuple type with a `never` in it, so a call that returns one
// does not return, however an alias spells it.
type AoeudEmpty = (never, int) | (int, never)

function aoeud_stop() -> AoeudEmpty throws string { throw "stop" }

function aoeud_narrow(x: int | string) -> string throws string {
    if (x is int) {
        aoeud_stop();
    }
    x
 // ^ string
}
