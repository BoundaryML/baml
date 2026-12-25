class CsvRow {
  name string
  count int
}

class OtherCsvRow {
  name string
}

// A generic class the runtime keeps to itself crosses as a reference at its
// type arguments, and comes back as itself.
function int_parse_cache() -> sap._ParseCache<int> {
  sap._new_parse_cache<int>()
}

function same_parse_cache(cache: sap._ParseCache<int>) -> sap._ParseCache<int> {
  cache
}

// Parse through a cache that came back from the host: it parses at the type
// argument it was made with.
function parse_final_with(cache: sap._ParseCache<int>, json: string) -> int {
  cache._parse_final(json)
}
