/// The COMPLETE record. Repair attempts, feedback, failures — everything that
/// happened is an event.
class Journal {
    mut log: root.events.Event[],

    implements baml.Clone {}

    function entries(self) -> root.events.Event[] lends { self } {
        lend self.log
    }

    /// A journal for one run of a spec, with RunStarted appended.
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

    /// The driving runner is the only writer; clients and tools never append.
    function append_all(mut self, own events: root.events.Event[]) -> void {
        for (own e in events) {
            self.log.push(own e);
        }
    }
}
