global BRANCH_STEP = 3n;

global DEPTH_STEP = 2n;

/// The smallest change in NPath worth a table row, on top of doubling or
/// halving: NPath multiplies, so 1 to 2 paths is noise.
global NPATH_STEP = 4n;

class MetricChange {
    metric: Metric,
    before: bigint,
    after: bigint,

    function significant(self) -> bool {
        own smaller = self.before.min(self.after);
        own larger = self.before.max(self.after);
        own step = larger - smaller;
        match (self.metric) {
            Metric.NPath => larger >= smaller * 2n && step >= NPATH_STEP,
            Metric.Nesting | Metric.Exits => step >= DEPTH_STEP,
            Metric.Cognitive | Metric.Cyclomatic => step >= BRANCH_STEP,
        }
    }

    function growth(self) -> Ratio {
        Ratio.new(self.after, self.before.max(1n))
    }

    function shrinkage(self) -> Ratio {
        Ratio.new(self.before, self.after.max(1n))
    }

    implements baml.ToString {
        function to_string(self) -> string {
            `${metric_word(self.metric)} ${count(self.before)} &rarr; ${count(self.after)}`
        }
    }
}

class FunctionChange {
    report: FunctionReport,
    changes: MetricChange[],

    function between(before: FunctionReport, after: FunctionReport) -> Self {
        FunctionChange {
            report: after,
            changes: ALL_METRICS.filter_map((m) -> {
                own change = MetricChange { metric: m, before: before.value(m), after: after.value(m) };
                if (change.before != change.after) {
                    change
                } else {
                    null
                }
            }),
        }
    }

    function worse(self) -> bool {
        self.changes.some((c) -> {
            c.after > c.before
        })
    }

    function significant(self) -> bool {
        self.changes.some((c) -> {
            c.significant()
        })
    }

    function largest_move(self) -> Ratio {
        own moves = self.changes.map((c) -> {
            if (self.worse()) {
                c.growth()
            } else {
                c.shrinkage()
            }
        });
        moves.reduce(
            (largest, r) -> {
                largest.max(r)
            },
            Ratio.new(0n, 1n),
        )
    }

    implements baml.ToString {
        function to_string(self) -> string {
            own direction = if (self.worse()) {
                "**Worse**"
            } else {
                "**Better**"
            };
            `${direction}: ${self.changes.map((c) -> { c.to_string() }).join(", ")}`
        }
    }
}

function by_largest_move(changes: FunctionChange[]) -> FunctionChange[] {
    changes.sort_by((a, b) -> {
        own by_move = b.largest_move().cmp(a.largest_move());
        match (by_move) {
            baml.ops.Ordering.Equal => a.report.key().cmp(b.report.key()),
            _ => by_move,
        }
    })
}

class Unmeasured {
}

type Outcome = Comparison | Unmeasured;

class Comparison {
    worse: FunctionChange[],
    better: FunctionChange[],
    added: FunctionReport[],
    removed: int,
    before: Summary,
    after: Summary,

    function new(base: Report, head: Report) -> Self {
        own base_functions = base.functions_by_key();
        own head_functions = head.functions_by_key();
        own changed = head_functions.values()
            .iter()
            .filter_map((after) -> {
                match (base_functions.get(after.key())) {
                    null => null,
                    own before: FunctionReport => FunctionChange.between(before, after),
                }
            })
            .filter((c) -> {
                c.changes.length() > 0
            })
            .collect();
        Comparison {
            worse: by_largest_move(
                changed.filter((c) -> {
                    c.worse()
                }),
            ),
            better: by_largest_move(
                changed.filter((c) -> {
                    !c.worse()
                }),
            ),
            added: head_functions.values()
                .iter()
                .filter((f) -> {
                    !base_functions.has(f.key())
                })
                .collect()
                .sort_by((a, b) -> {
                    match (b.cognitive.cmp(a.cognitive)) {
                        baml.ops.Ordering.Equal => a.name.cmp(b.name),
                        own by_cognitive => by_cognitive,
                    }
                }),
            removed: base_functions.keys()
                .iter()
                .filter((key) -> {
                    !head_functions.has(key)
                })
                .count(),
            before: base.summary(),
            after: head.summary(),
        }
    }

    function changed(self) -> bool {
        self.worse || self.better || self.added || self.removed
    }

    function headline(self) -> string {
        [self.verdict(), self.arrivals(), self.size_change()]
            .filter_map((sentence) -> {
                sentence
            })
            .join(" ")
    }

    function verdict(self) -> string {
        if (!self.changed()) {
            return "**No function changed complexity.**";
        }
        own worse = match (self.worse.length()) {
            0 => "**No function got worse**",
            own n => `**${plural(n, "function")} got worse**`,
        };
        if (self.better) {
            return `${worse}, ${self.better.length()} got better.`;
        }
        `${worse}.`
    }

    function arrivals(self) -> string? {
        own parts = [
            if (self.added) {
                `${self.added.length()} new`
            } else {
                null
            },
            if (self.removed) {
                `${self.removed} removed`
            } else {
                null
            },
        ]
            .filter_map((part) -> {
                part
            });
        if (!parts) {
            return null;
        }
        `${parts.join(", ")}.`
    }

    function size_change(self) -> string? {
        if (self.before.lines == self.after.lines) {
            return null;
        }
        `Lines ${count(self.before.lines)} &rarr; ${count(self.after.lines)}.`
    }
}
