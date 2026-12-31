// R8 (S15 residue): csv reader iteration + Record.get<T>
//
// The S15 residue's `rec.get<int>("n")` failure is upstream of the call:
// `for (own rec in r)` over `Reader` (which `implements iter.Iterable`
// and `iter.Iterator`) must type `rec` as `Record` through the
// iterator protocol (peeling `| iter.Done` off `next`'s result); the
// turbofished `get<int>` then gives `int?`.
function csv_get(rec: baml.csv.Record) -> int throws baml.csv.Error {
    own v = rec.get<int>("n");
     // ^ int | null
    0
}

function csv_iter() -> int throws baml.csv.Error | baml.errors.Io {
    own r = baml.csv.reader("n\n1\n2\n3\n");
     // ^ baml.csv.Reader
    own total = 0;
    for (own rec in r) {
        own x = rec;
         // ^ baml.csv.Record
        total += match (rec.get<int>("n")) {
            null => 0,
            own v: int => v,
        };
    }
    total
}
