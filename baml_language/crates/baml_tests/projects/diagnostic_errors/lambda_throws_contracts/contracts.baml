class UnusedError {}
type OpenErrors = unknown

function Named() -> int throws string | int { throw 1 }

function Lambdas(value: unknown) -> int throws never {
    own unused = () -> int throws string | int { throw 1 };
    own imprecise = () -> int throws unknown { 1 };
    own mixed = () -> int throws OpenErrors | UnusedError { throw value };
    own violation = () -> int throws string { throw 1 };
    own covered = () -> int throws string { throw "boom" };
    own open = () -> int throws string | _ { throw 1 };
    1
}

function Accept(callback: () -> int throws string | int) -> int { 1 }

function Contextual() -> int {
    Accept(() -> int { throw 1 })
}
