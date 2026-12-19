function weight(weight: float) -> root.engine.Weight throws never {
    root.engine.Weight {
        weight: weight,
        hinge: null,
    }
}

function penalty(weight: float, allowance: float, hard_cap: float) -> root.engine.Weight
    throws never
{
    root.engine.Weight {
        weight: weight,
        hinge: root.engine.Hinge {
            allowance: allowance,
            hard_cap: hard_cap,
        },
    }
}

function default_weights() -> root.engine.Weights throws never {
    root.engine.Weights {
        entries: {
            "rules": weight(1.0),
            "flips": weight(1.5),
            "traps": weight(2.0),
            "size": penalty(-0.05, 10.0, 40.0),
            "depth": penalty(-0.5, 3.0, 6.0),
            "width": penalty(-0.2, 3.0, 8.0),
            "boring": weight(-2.0),
        },
    }
}

function default_budget() -> root.engine.Budget throws never {
    root.engine.Budget {
        per_step: 3,
        draws: 3,
        redraws: 2,
    }
}
