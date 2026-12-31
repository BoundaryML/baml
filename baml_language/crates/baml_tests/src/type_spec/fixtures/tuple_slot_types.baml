type TisPair = (int, string);

function tis_static(t: (int, string, bool)) -> bool throws never {
    own a = t.0;
     // ^ int
    own b = t.1;
     // ^ string
    own c = t.2;
     // ^ bool
    c
}

function tis_optional(t: (int?, string)?) -> int? throws never {
    own a = t?.1;
     // ^ string | null
    own b = t?.0;
     // ^ int | null
    b
}

function tis_nested(t: ((int, (bool,)), string)) -> bool throws never {
    own a = t.0.1.0;
     // ^ bool
    a
}
