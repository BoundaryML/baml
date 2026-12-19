use baml_tests::baml_test;
use bex_engine::BexExternalValue;

#[track_caller]
fn values(output: Result<BexExternalValue, impl std::fmt::Debug>) -> Vec<BexExternalValue> {
    match output.expect("main runs") {
        BexExternalValue::Array { items, .. } => items,
        other => panic!("main returns an array, got {other:?}"),
    }
}

#[track_caller]
fn strings(output: Result<BexExternalValue, impl std::fmt::Debug>) -> Vec<String> {
    values(output)
        .into_iter()
        .map(|item| match item {
            BexExternalValue::String(s) => s.to_string(),
            other => panic!("a log entry is a string, got {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn an_abandoned_stdlib_stream_is_finalized() {
    let output = baml_test!(
        r####"
class Note {
    title: string,
    body: string,
}

function ExtractNote(input: string) -> Note {
    client: "openai/gpt-4o-mini"
    prompt: `Summarize ${input}. ${ctx.output_format()}`
}

class ChunkedStreamClient {
    chunks: string[],

    implements ai.Client {
        function requested_model(self) -> string {
            "chunked"
        }
        function provider(self) -> string {
            "test"
        }

        function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
            let _ = input;
            baml.http.Request {
                method: "POST",
                url: "https://example.invalid/chunked",
                headers: {},
                body: "{}",
            }
        }

        function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
            let _ = input;
            ai.ModelTurn {
                child_turns: [],
                calls: [],
                content: [ai.content.Text { text: self.chunks.join("") }],
                stop_reason: ai.content.StopReason.Complete,
            }
        }
    }

    implements ai.stream.StreamingClient {
        function invoke_stream(self, input: ai.ModelTurnInput) -> ai.stream.TurnStream {
            let _ = input;
            ai.stream.TurnStream.from_chunks(self.chunks)
        }
    }
}

function abandon() -> trace.Span {
  let stream = ExtractNote@stream("x", client = ChunkedStreamClient { chunks: ["{"] });
  stream._span
}

function main() -> bool[] {
  let span = abandon();
  let before = span.is_closed();
  baml.sys.collect_garbage();
  [before, span.is_closed()]
}
"####
    );
    let closed: Vec<bool> = values(output.result)
        .into_iter()
        .map(|item| match item {
            BexExternalValue::Bool(b) => b,
            other => panic!("expected a bool, got {other:?}"),
        })
        .collect();
    assert_eq!(closed, [false, true]);
}

#[tokio::test]
async fn an_instance_built_through_reflection_is_finalized() {
    let output = baml_test!(
        r####"
class Resource {
  log: string[],
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.push("cleaned");
    }
  }
}

function abandon(log: string[]) -> null {
  let resource = reflect.Class.instantiate<Resource>({ "log": log });
  resource.log.push("created");
  null
}

function main() -> string[] {
  let log: string[] = [];
  abandon(log);
  baml.sys.collect_garbage();
  log
}
"####
    );
    assert_eq!(strings(output.result), ["created", "cleaned"]);
}

#[tokio::test]
async fn an_instance_nothing_reads_is_still_finalized() {
    use baml_tests::engine::{OptLevel, run_test};
    let source = r####"
class Resource {
  log: string[],
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.push("cleaned");
    }
  }
}

function make(log: string[]) -> Resource { Resource { log: log } }

function abandon(log: string[]) -> null {
  let unused = Resource { log: log };
  let _ = Resource { log: log };
  let made = make(log);
  null
}

function main() -> string[] {
  let log: string[] = [];
  abandon(log);
  baml.sys.collect_garbage();
  log
}
"####;
    for opt in [OptLevel::Zero, OptLevel::One, OptLevel::Two] {
        let output = run_test(source, "main", indexmap::IndexMap::new(), opt).await;
        assert_eq!(
            strings(output.result),
            ["cleaned", "cleaned", "cleaned"],
            "{opt:?}"
        );
    }
}
