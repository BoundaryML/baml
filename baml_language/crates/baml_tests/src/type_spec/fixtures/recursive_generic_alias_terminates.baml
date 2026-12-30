// A generic alias that refers to itself is an error at its declaration
// (E0068). A use of it has the error type, so checking code that uses it ends.
type RgaTree<T> = T | RgaTree<T>[]
type RgaGrowing<T> = T | RgaGrowing<T[]>[] | RgaGrowing<T?>[]
type RgaEven<T> = T | RgaOdd<T>[]
type RgaOdd<T> = RgaEven<T> | null

function rga_match(x: RgaTree<int>) -> string throws never {
    match (x) {
        // ^ !error
        let n: int => "int",
        _ => "list",
    }
}

function rga_coalesce(x: RgaTree<int>?, y: RgaTree<int>) -> RgaTree<int> throws never {
    x ?? y
 // ^^^^^^ !error
}

function rga_growing(x: RgaGrowing<int>) -> string throws never {
    match (x) {
        // ^ !error
        let n: int => "int",
        _ => "list",
    }
}

function rga_mutual(x: RgaEven<int>) -> string throws never {
    match (x) {
        // ^ !error
        let n: int => "int",
        _ => "other",
    }
}
