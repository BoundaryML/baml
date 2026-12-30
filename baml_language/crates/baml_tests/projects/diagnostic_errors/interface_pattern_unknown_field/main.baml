// An interface pattern names declared fields only, like a class pattern
interface Named {
    name: string
}

function reads_missing_field(x: Named) -> bool {
    x is Named { nofield: 1 }
}
