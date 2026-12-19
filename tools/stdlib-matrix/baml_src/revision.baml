class PriorSymbol {
    id: string,
    kind: string,
    origin: string,
    display: string,
    generics: string[],
    ty: string?,
    resolved: string?,
    default: string?,
    signature: SymbolSignature?,
    doc: string?,
    references: string[],
}

class PriorReport {
    format_version: int,
    provenance: MatrixProvenance,
    baml: PriorSymbol[],
    ts: TsSymbol[],
    judgements: Judgement[],
}

class Revision {
    provenance: MatrixProvenance,
    texts: map<string, string>,
    baml_ids: map<string, bool>,
    judgements: map<string, Judgement[]>,
}

function field_separator() -> string {
    b"\x0b".to_string()
}

function declaration_text(
    kind: string,
    display: string,
    generics: string[],
    ty: string?,
    resolved: string?,
    fallback: string?,
    signature: string,
    doc: string?,
) -> string {
    [
        kind,
        display,
        generics.join(","),
        ty ?? "",
        resolved ?? "",
        fallback ?? "",
        signature,
        doc ?? "",
    ]
        .join(field_separator())
}

function baml_symbol_text(symbol: BamlSymbol) -> string {
    declaration_text(
        symbol.kind,
        symbol.display,
        symbol.generics,
        symbol.ty,
        symbol.resolved,
        symbol.default,
        symbol.signature?.display ?? "",
        symbol.doc,
    )
}

function prior_symbol_text(symbol: PriorSymbol) -> string {
    declaration_text(
        symbol.kind,
        symbol.display,
        symbol.generics,
        symbol.ty,
        symbol.resolved,
        symbol.default,
        symbol.signature?.display ?? "",
        symbol.doc,
    )
}

function ts_symbol_text(symbol: TsSymbol) -> string {
    [symbol.origin, symbol.display, symbol.signature, symbol.doc ?? "", symbol.since].join(
        field_separator(),
    )
}

function load_revision(path: string) -> Revision {
    let report = baml.json.to<PriorReport>(baml.json.parse(baml.fs.read(path))) catch (_) {
        baml.json.ParseError => {
            throw baml.errors.InvalidArgument {
                message: `${path} is not valid JSON; regenerate it with tools/stdlib-matrix/run`,
            }
        },
        baml.json.DecodeError => {
            throw baml.errors.InvalidArgument {
                message: `${path} does not match the current report model, probably written by an older tool; regenerate it with tools/stdlib-matrix/run`,
            }
        },
    };
    if (report.format_version != 2) {
        throw baml.errors.InvalidArgument {
            message: `${path} has report format_version ${report.format_version} (expected 2); regenerate it with tools/stdlib-matrix/run`,
        };
    }

    let texts: map<string, string> = {};
    let baml_ids: map<string, bool> = {};
    for (let symbol in report.baml) {
        let _ = texts.set(symbol.id, prior_symbol_text(symbol));
        let _ = baml_ids.set(symbol.id, true);
    }
    for (let symbol in report.ts) {
        let _ = texts.set(symbol.id, ts_symbol_text(symbol));
    }
    let judgements: map<string, Judgement[]> = {};
    for (let judgement in report.judgements) {
        let bucket: Judgement[] = judgements.get(judgement.ts) ?? [];
        bucket.push(judgement);
        let _ = judgements.set(judgement.ts, bucket);
    }
    Revision {
        provenance: report.provenance,
        texts: texts,
        baml_ids: baml_ids,
        judgements: judgements,
    }
}

function revision_of(matrix: SymbolMatrix) -> Revision {
    let judgements: map<string, Judgement[]> = {};
    for (let judgement in matrix.judgements) {
        let bucket: Judgement[] = judgements.get(judgement.ts) ?? [];
        bucket.push(judgement);
        let _ = judgements.set(judgement.ts, bucket);
    }
    let baml_ids: map<string, bool> = {};
    for (let symbol in matrix.baml) {
        let _ = baml_ids.set(symbol.id, true);
    }
    Revision {
        provenance: matrix.provenance,
        texts: current_texts(matrix),
        baml_ids: baml_ids,
        judgements: judgements,
    }
}

function current_texts(matrix: SymbolMatrix) -> map<string, string> {
    let texts: map<string, string> = {};
    for (let symbol in matrix.baml) {
        let _ = texts.set(symbol.id, baml_symbol_text(symbol));
    }
    for (let symbol in matrix.ts) {
        let _ = texts.set(symbol.id, ts_symbol_text(symbol));
    }
    texts
}

function is_fresh(
    id: string,
    references: string[],
    now: map<string, string>,
    before: Revision,
) -> bool {
    let fresh = before.texts.get(id) == now.get(id) && before.texts.has(id);
    for (let reference in references) {
        if (!fresh) {
            continue;
        }
        fresh = before.texts.has(reference) && before.texts.get(reference) == now.get(reference);
    }
    fresh
}

class CarryOutcome {
    matrix: SymbolMatrix,
    carried: int,
    queued: int,
}

function baml_surface_grew(matrix: SymbolMatrix, before: Revision) -> bool {
    let grew = false;
    for (let symbol in matrix.baml) {
        if (!before.baml_ids.has(symbol.id)) {
            grew = true;
        }
    }
    grew
}

function judgement_carries(
    judgement: Judgement,
    now: map<string, string>,
    before: Revision,
    baml_grew: bool,
    references: map<string, string[]>,
) -> bool {
    if (!judgement_pairs(judgement) && judgement.verdict != "unnecessary") {
        return !baml_grew;
    }
    let carries = true;
    for (let id in judgement.baml) {
        if (!is_fresh_transitively(id, now, before, references)) {
            carries = false;
        }
    }
    carries
}

function is_fresh_transitively(
    start: string,
    now: map<string, string>,
    before: Revision,
    references: map<string, string[]>,
) -> bool {
    let no_references: string[] = [];
    let seen: map<string, bool> = {};
    let pending: string[] = [start];
    while (pending.length() > 0) {
        let id = match (pending.pop()) {
            null => {
                break;
            },
            let popped: string => popped,
        };
        if (seen.has(id)) {
            continue;
        }
        let _ = seen.set(id, true);
        if (!before.texts.has(id) || before.texts.get(id) != now.get(id)) {
            return false;
        }
        for (let reference in references.get(id) ?? no_references) {
            if (!seen.has(reference)) {
                pending.push(reference);
            }
        }
    }
    true
}

function baml_references(matrix: SymbolMatrix) -> map<string, string[]> {
    let references: map<string, string[]> = {};
    for (let symbol in matrix.baml) {
        let _ = references.set(symbol.id, symbol.references);
    }
    references
}

function apply_revision(matrix: SymbolMatrix, before: Revision) -> CarryOutcome {
    let now = current_texts(matrix);
    let grew = baml_surface_grew(matrix, before);
    let references = baml_references(matrix);
    let carried: Judgement[] = [];
    let carried_for: map<string, bool> = {};
    let queued = 0;

    for (let symbol in matrix.ts) {
        let prior: Judgement[] = before.judgements.get(symbol.id) ?? [];
        if (prior.length() == 0 || !is_fresh(symbol.id, symbol.references, now, before)) {
            queued += 1;
            continue;
        }
        let all_carry = true;
        for (let judgement in prior) {
            if (!judgement_carries(judgement, now, before, grew, references)) {
                all_carry = false;
            }
        }
        if (!all_carry) {
            queued += 1;
            continue;
        }
        let _ = carried_for.set(symbol.id, true);
        for (let judgement in prior) {
            carried.push(judgement);
        }
    }

    let kept: Judgement[] = [];
    for (let judgement in matrix.judgements) {
        if (!carried_for.has(judgement.ts)) {
            kept.push(judgement);
        }
    }
    for (let judgement in carried) {
        kept.push(judgement);
    }
    matrix.judgements = kept;
    matrix.counts = recount(matrix);
    CarryOutcome { matrix: matrix, carried: carried.length(), queued: queued }
}
