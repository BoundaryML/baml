function rule_orders(seeds: int) -> root.engine.RuleOrder[] throws never {
    let servable = items().filter((item) -> { item.status() is root.engine.Verified });
    let traces = servable.flat_map((item) -> {
        let id = item.id();
        baml.iter.Range.new(0, seeds)
            .filter_map((i) -> {
                let candidate =
                    root.engine.generate(item, root.engine.seed_for(id, i)) ?? return null;
                candidate.castings.map((casting) -> { casting.rules })
            })
            .collect()
            .flat_map((rules) -> { rules })
    });
    rules().filter_map((rule) -> {
        if (is_site_rule(rule.name)) {
            return null;
        }
        let orders = traces.filter_map((trace) -> {
            if (trace.at(-1) == rule.name) {
                trace.length()
            } else {
                null
            }
        });
        let sorted = orders.sort_by_key((n) -> { n });
        let highest = sorted.at(-1) ?? return null;
        let lowest = sorted.at(0) ?? return null;
        root.engine.RuleOrder {
            rule: rule.name,
            lowest,
            highest,
        }
    })
}
