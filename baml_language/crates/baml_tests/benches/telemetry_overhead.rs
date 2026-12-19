#![allow(clippy::disallowed_methods)]

use std::{path::Path, sync::Arc};

use baml_compiler2_emit::OptLevel;
use baml_db::{CheckedWorld, ProjectDatabase};
use baml_tests::engine::TestDbExt;
use bex_engine::{BexEngine, EngineConfig, FunctionCallContextBuilder, TelemetryRecording};
use btel_settings::artifact::{ArtifactTelemetry, RecordingLevel};
use divan::{Bencher, black_box};
use sys_native::{CallId, SysOpsExt};

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("Skipping telemetry_overhead in debug/test profile.");
        return;
    }
    if std::env::var_os("DIVAN_MAX_TIME").is_none() {
        unsafe { std::env::set_var("DIVAN_MAX_TIME", "3") };
    }
    divan::main();
}

fn bench_main(bencher: Bencher, source: &str, recording: bool) {
    let mut db = ProjectDatabase::new();
    let package = db.workspace(Path::new("."));
    db.file("bench.baml", source);
    let program = CheckedWorld::collect(&db, package)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("benchmark compilation failed");
    let sys_ops = Arc::new(sys_native::SysOps::native());
    let dir = tempfile::tempdir().expect("recording directory");
    let config = if recording {
        EngineConfig {
            recording: Some(TelemetryRecording::local_files(
                dir.path(),
                btel_recorder::RecordingConfig::default(),
            )),
            ..EngineConfig::default()
        }
    } else {
        EngineConfig {
            artifact_telemetry: Some(ArtifactTelemetry {
                recording_level: RecordingLevel::Off,
                ..ArtifactTelemetry::default()
            }),
            ..EngineConfig::default()
        }
    };
    let engine = BexEngine::new_with_config(program, sys_ops, vec![], config)
        .expect("benchmark engine creation failed");
    let engine = Arc::new(engine);
    let rt = tokio::runtime::Runtime::new().expect("failed to build tokio runtime");
    bencher.bench(|| {
        let context = FunctionCallContextBuilder::new(CallId::next()).build();
        black_box(
            rt.block_on(engine.call_function("main", vec![], context, true))
                .expect("benchmark execution failed"),
        )
    });
    rt.block_on(engine.shutdown());
}

macro_rules! scenario {
    ($name:ident, $source:expr) => {
        mod $name {
            use super::*;
            #[divan::bench]
            fn off(bencher: Bencher) {
                bench_main(bencher, $source, false);
            }
            #[divan::bench]
            fn on(bencher: Bencher) {
                bench_main(bencher, $source, true);
            }
        }
    };
}

const TYPES: &str = r#"
enum Country { US, UK, FR }
enum ContactKind { Email, Phone }
class Address { street: string, city: string, country: Country }
class Contact { kind: ContactKind, value: string }
class Person { name: string, address: Address, contacts: Contact[], manager: Person? }
class Resume { name: string, age: int? }
class Box<T> { value: T, items: T[] }
class A { x: int }
class B { y: string }
class C { z: bool }
class D { w: float }
enum Status { Active, Inactive }
function Add(a: int, b: int) -> int { a + b }
function Pick<T>(x: T) -> T { x }
function None<T>() -> int { 1 }
"#;

scenario!(
    timing_only,
    &format!(
        "{TYPES}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 10000) {{ t = Add(t, i); i = i + 1; }}
    t
}}"
    )
);

scenario!(
    timing_two_sites,
    &format!(
        "{TYPES}
function Sub(a: int, b: int) -> int {{ a - b }}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 5000) {{ t = Add(t, i); t = Sub(t, 1); i = i + 1; }}
    t
}}"
    )
);

scenario!(
    timing_nested,
    &format!(
        "{TYPES}
function Outer(t: int, i: int) -> int {{ Add(t, i) }}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 5000) {{ t = Outer(t, i); i = i + 1; }}
    t
}}"
    )
);

scenario!(
    timing_four_sites,
    &format!(
        "{TYPES}
function Sub(a: int, b: int) -> int {{ a - b }}
function Mul(a: int, b: int) -> int {{ a * b }}
function Keep(a: int, b: int) -> int {{ a }}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 2500) {{ t = Add(t, i); t = Sub(t, 1); t = Mul(t, 1); t = Keep(t, i); i = i + 1; }}
    t
}}"
    )
);

scenario!(
    timing_chain3,
    &format!(
        "{TYPES}
function Mid(t: int, i: int) -> int {{ Add(t, i) }}
function Outer(t: int, i: int) -> int {{ Mid(t, i) }}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 3334) {{ t = Outer(t, i); i = i + 1; }}
    t
}}"
    )
);

scenario!(
    span_without_capture,
    &format!(
        "{TYPES}
function main() -> int {{
    let r = Resume {{ name: \"ann\", age: 3 }};
    let i = 0;
    while (i < 10000) {{ let x = Pick(r, $trace = trace.span()); i = i + 1; }}
    i
}}"
    )
);

scenario!(type_args_repeated, &format!("{TYPES}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 10000) {{ t = t + None<Box<Resume>>($trace = trace.span(inputs = true)); i = i + 1; }}
    t
}}"));

scenario!(instance_inputs_repeated, &format!("{TYPES}
function main() -> int {{
    let r = Resume {{ name: \"ann\", age: 3 }};
    let i = 0;
    while (i < 10000) {{ let x = Pick(r, $trace = trace.span(inputs = true)); let s = Pick(Status.Active, $trace = trace.span(inputs = true)); i = i + 1; }}
    i
}}"));

scenario!(
    type_args_alternating,
    &format!(
        "{TYPES}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 2500) {{
        t = t + None<A>($trace = trace.span(inputs = true));
        t = t + None<B[]>($trace = trace.span(inputs = true));
        t = t + None<map<string, C>>($trace = trace.span(inputs = true));
        t = t + None<D?>($trace = trace.span(inputs = true));
        i = i + 1;
    }}
    t
}}"
    )
);

scenario!(
    new_runtime_class_each_call,
    &format!(
        "{TYPES}
function MakeAndUse(i: int) -> int {{
    let b = reflect.class.builder(\"Temp\");
    b.field(\"i\", reflect.Type.of<int>());
    b.field(\"name\", reflect.Type.of<string>());
    let t = b.build();
    type Temp = unreflect(t.as_type())
    None<Temp[]>($trace = trace.span(inputs = true))
}}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 1000) {{ t = t + MakeAndUse(i); i = i + 1; }}
    t
}}"
    )
);

scenario!(
    runtime_classes_under_collection,
    &format!(
        "{TYPES}
function MakeAndUse(i: int) -> int {{
    let b = reflect.class.builder(\"Temp\");
    b.field(\"i\", reflect.Type.of<int>());
    let t = b.build();
    type Temp = unreflect(t.as_type())
    None<Temp>($trace = trace.span(inputs = true))
}}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 500) {{
        t = t + MakeAndUse(i);
        if (i % 10 == 0) {{ baml.sys.collect_garbage(); }}
        i = i + 1;
    }}
    t
}}"
    )
);

scenario!(
    nested_type_args_repeated,
    &format!(
        "{TYPES}
function main() -> int {{
    let t = 0; let i = 0;
    while (i < 10000) {{ t = t + None<Person>($trace = trace.span(inputs = true)); i = i + 1; }}
    t
}}"
    )
);

scenario!(nested_instance_inputs_repeated, &format!("{TYPES}
function main() -> int {{
    let p = Person {{
        name: \"ann\",
        address: Address {{ street: \"1 Main\", city: \"Paris\", country: Country.FR }},
        contacts: [Contact {{ kind: ContactKind.Email, value: \"a@b.c\" }}, Contact {{ kind: ContactKind.Phone, value: \"123\" }}],
        manager: null,
    }};
    let i = 0;
    while (i < 10000) {{ let x = Pick(p, $trace = trace.span(inputs = true)); i = i + 1; }}
    i
}}"));
