function type_of_spelling(declarations: string, spelling: string) -> Spelled throws never {
    let source = `
        ${declarations}
        class ProbeHolder {
            probed: ${spelling},
        }

        function probe() -> reflect.Type? throws never {
            match (ProbeHolder.type().as_class()) {
                let holder: reflect.Class => match (holder.fields().at(0)) {
                    let field: reflect.class.Field => field.type,
                    null => null,
                },
                null => null,
            }
        }
    `;
    match (compile({ "probe.baml": source })) {
        let failed: CompileFailed => failed,
        let threw: InitThrew => threw,
        let package: reflect.Package => {
            let probe = package.find_function<ProbeFn>("root.probe") catch (e) {
                reflect.errors.CompilationError => null,
            };
            if (probe != null) {
                match (probe()) {
                    let t: reflect.Type => t,
                    null => InitThrew {
                        message: "the probe field's type did not reflect",
                    },
                }
            } else {
                InitThrew {
                    message: "probe function missing from the compiled package",
                }
            }
        },
    }
}

type Spelled = reflect.Type | CompileFailed | InitThrew;

type ProbeFn = () -> reflect.Type? throws never;
