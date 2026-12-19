class CodeExample {
    typescript: string,
    baml: string,
    note: string?,
}

class Judgement {
    ts: string,
    baml: string[],
    verdict: string,
    basis: string,
    confidence: string?,
    reason: string?,
    divergence: string?,
    rejected: string[],
    verified: bool,
    example: CodeExample?,
}

class PassFailure {
    pass: string,
    subject: string,
    reason: string,
}

class MatrixCounts {
    baml_symbols: int,
    ts_symbols: int,
    judgements: int,
    matched: int,
    unnecessary: int,
    unmatched: int,
    unjudged: int,
    baml_unclaimed: int,
}

class SymbolMatrix {
    format_version: int,
    provenance: MatrixProvenance,
    baml: BamlSymbol[],
    ts: TsSymbol[],
    judgements: Judgement[],
    failures: PassFailure[],
    counts: MatrixCounts,
}

function judgement_pairs(judgement: Judgement) -> bool {
    judgement_pairs_verdict(judgement.verdict)
}

function judgement_pairs_verdict(verdict: string) -> bool {
    verdict == "match" || verdict == "divergent"
}

function judgement_rank(verdict: string) -> int {
    match (verdict) {
        "divergent" => 4,
        "match" => 3,
        "unnecessary" => 2,
        "none" => 1,
        _ => 0,
    }
}

function verdict_of(judgements: Judgement[]) -> string {
    let strongest = "";
    for (let judgement in judgements) {
        if (judgement_rank(judgement.verdict) > judgement_rank(strongest)) {
            strongest = judgement.verdict;
        }
    }
    strongest
}

function recount(matrix: SymbolMatrix) -> MatrixCounts {
    let verdicts: map<string, string> = {};
    let baml_claimed: map<string, bool> = {};
    for (let judgement in matrix.judgements) {
        let strongest = verdicts.get(judgement.ts) ?? "";
        if (judgement_rank(judgement.verdict) > judgement_rank(strongest)) {
            let _ = verdicts.set(judgement.ts, judgement.verdict);
        }
        for (let id in judgement.baml) {
            let _ = baml_claimed.set(id, true);
        }
    }
    let matched = 0;
    let unnecessary = 0;
    let unmatched = 0;
    let unjudged = 0;
    for (let symbol in matrix.ts) {
        match (verdicts.get(symbol.id) ?? "") {
            "match" => {
                matched += 1;
            },
            "divergent" => {
                matched += 1;
            },
            "unnecessary" => {
                unnecessary += 1;
            },
            "none" => {
                unmatched += 1;
            },
            _ => {
                unjudged += 1;
            },
        }
    }
    let baml_unclaimed = 0;
    for (let symbol in matrix.baml) {
        if (!baml_claimed.has(symbol.id)) {
            baml_unclaimed += 1;
        }
    }
    MatrixCounts {
        baml_symbols: matrix.baml.length(),
        ts_symbols: matrix.ts.length(),
        judgements: matrix.judgements.length(),
        matched: matched,
        unnecessary: unnecessary,
        unmatched: unmatched,
        unjudged: unjudged,
        baml_unclaimed: baml_unclaimed,
    }
}

function build_symbol_matrix(
    export_doc: PackageExportDoc,
    ts_doc: TsSurfaceDoc,
    baml_surface_sha256: string,
) -> SymbolMatrix {
    let baml_symbols = extract_symbols(export_doc);
    let ts_symbols = extract_ts_symbols(ts_doc);
    let judgements: Judgement[] = [];
    let no_failures: PassFailure[] = [];
    let matrix = SymbolMatrix {
        format_version: 2,
        provenance: MatrixProvenance {
            baml_surface_sha256: baml_surface_sha256,
            export_format_version: export_doc.format_version,
            typescript_version: ts_doc.typescript_version,
            types_node_version: ts_doc.types_node_version,
        },
        baml: baml_symbols,
        ts: ts_symbols,
        judgements: judgements,
        failures: no_failures,
        counts: MatrixCounts {
            baml_symbols: 0,
            ts_symbols: 0,
            judgements: 0,
            matched: 0,
            unnecessary: 0,
            unmatched: 0,
            unjudged: 0,
            baml_unclaimed: 0,
        },
    };
    matrix.counts = recount(matrix);
    matrix
}
