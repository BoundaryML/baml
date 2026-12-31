enum Metric {
    Cognitive,
    Cyclomatic,
    NPath,
    Nesting,
    Exits,
}

global ALL_METRICS: Metric[] = [Metric.Cognitive, Metric.Cyclomatic, Metric.NPath, Metric.Nesting, Metric.Exits];

function metric_word(metric: Metric) -> string {
    match (metric) {
        Metric.NPath => "NPath",
        _ => metric.to_string().to_lower_case(),
    }
}

class FunctionKey {
    name: string,
    file: string,

    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering {
            if (self.name != other.name) {
                self.name.cmp(other.name)
            } else {
                self.file.cmp(other.file)
            }
        }
    }
}

class FunctionReport {
    name: string,
    file: string,
    start_line: int,
    end_line: int,
    cognitive: bigint,
    cyclomatic: bigint,
    npath: bigint,
    nesting: bigint,
    exits: bigint,

    function key(self) -> FunctionKey {
        FunctionKey { name: self.name, file: self.file }
    }

    function value(self, metric: Metric) -> bigint {
        match (metric) {
            Metric.Cognitive => self.cognitive,
            Metric.Cyclomatic => self.cyclomatic,
            Metric.NPath => self.npath,
            Metric.Nesting => self.nesting,
            Metric.Exits => self.exits,
        }
    }
}

class FileReport {
    file: string,
    lines: bigint,
}

class Report {
    functions: FunctionReport[],
    files: FileReport[],

    function parse(text: string) -> Self throws baml.json.ParseError | baml.json.DecodeError {
        own report = baml.json.decode<Report>(text);
        Report {
            functions: report.functions.map((f) -> {
                FunctionReport { ...f, file: f.file.replace_all("\\", "/") }
            }),
            files: report.files.map((f) -> {
                FileReport { ...f, file: f.file.replace_all("\\", "/") }
            }),
        }
    }

    function functions_by_key(self) -> map<FunctionKey, FunctionReport> {
        own by_key: map<FunctionKey, FunctionReport> = {};
        for (own f in self.functions) {
            by_key.get_or_insert(f.key(), f);
        }
        by_key
    }

    function summary(self) -> Summary {
        own sums: map<Metric, bigint> = {};
        for (own m in ALL_METRICS) {
            sums.set(
                m,
                self.functions.reduce(
                    (total, f) -> {
                        total + f.value(m)
                    },
                    0n,
                ),
            );
        }
        Summary {
            functions: self.functions.length(),
            lines: self.files.reduce(
                (total, f) -> {
                    total + f.lines
                },
                0n,
            ),
            sums: sums,
        }
    }
}
