class CsvRow {
  name string
  count int
}

class OtherCsvRow {
  name string
}

function int_parse_cache() -> baml.sap._ParseCache<int> {
  baml.sap._new_parse_cache<int>()
}

function same_parse_cache(cache: baml.sap._ParseCache<int>) -> baml.sap._ParseCache<int> {
  cache
}

function parse_final_with(cache: baml.sap._ParseCache<int>, json: string) -> int {
  cache._parse_final(json)
}
