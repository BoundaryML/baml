// Interface aliases unfold in `extends` bounds (bare, pinning, and
// alias-to-alias spellings alike), while an alias whose target is not an
// interface is still rejected (E0145).

interface Tagged {
    type Label = string

    function id(self) -> int throws never
}

type TagAlias = Tagged
type TagPinned = Tagged<Label = int>
type TagChain = TagAlias
type IntAlias = int

function bare_alias_bound<T extends TagAlias>(t: T, v: unknown) -> bool {
    v is T.Label
}

function pinning_alias_bound<T extends TagPinned>(t: T) -> int {
    0
}

function chained_alias_bound<T extends TagChain>(t: T) -> int {
    0
}

class AliasBounded<T extends TagAlias> {
    value: T
}

function non_iface_alias_bound<T extends IntAlias>(t: T) -> int {
    0
}
