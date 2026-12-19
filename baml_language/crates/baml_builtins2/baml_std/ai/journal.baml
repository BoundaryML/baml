class Journal {
    log: root.events.Event[],

    function entries(self) -> root.events.Event[] {
        self.log
    }

    function new<Out>(spec: FunctionSpec<Out>) -> Journal {
        Journal {
            log: [
                root.events.RunStarted {
                    spec_name: spec.name(),
                    arguments: spec.arguments(),
                },
            ],
        }
    }

    function append_all(self, events: root.events.Event[]) -> void {
        for (let e in events) {
            self.log.push(e);
        }
    }
}
