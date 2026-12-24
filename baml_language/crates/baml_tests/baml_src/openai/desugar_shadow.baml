// A root-level namespace of the corpus package named like a standard library
// package. It is reached as `root.openai.…`; a written or lowered
// `openai.Client` anywhere in the package is the standard library's. See desugar_hygiene/desugar_hygiene.baml.
class Client { marker: int }
