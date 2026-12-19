function parse_export_text(text: string) -> PackageExportDoc {
    baml.json.to<PackageExportDoc>(baml.json.parse(text))
}

function load_baml_surface(path: string) -> PackageExportDoc {
    let doc = parse_export_text(baml.fs.read(path));
    if (doc.format_version != 1) {
        throw baml.errors.InvalidArgument {
            message: `unsupported export format_version ${doc.format_version} in ${path} (expected 1)`,
        };
    }
    doc
}

class ReportHeader {
    format_version: int,
    provenance: MatrixProvenance,
    counts: MatrixCounts,
}

function load_report(path: string) -> ReportHeader {
    let report = baml.json.to<ReportHeader>(baml.json.parse(baml.fs.read(path))) catch (_) {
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
    report
}

function load_ts_surface(path: string) -> TsSurfaceDoc {
    let doc = baml.json.decode<TsSurfaceDoc>(baml.fs.read(path));
    if (doc.format_version != 2) {
        throw baml.errors.InvalidArgument {
            message: `unsupported ts-surface format_version ${doc.format_version} in ${path} (expected 2); regenerate it with tools/stdlib-matrix/run`,
        };
    }
    doc
}
