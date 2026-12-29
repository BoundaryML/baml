//! BEP-042: the collector finalizes the same instances now that it checks a
//! list of finalizable instances instead of walking every object in
//! from-space. Each test needs a program of its own (the corpus is one
//! program); the expected logs are what the full walk produced.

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

/// The stdlib's `ai.stream.Stream` defines `cleanup`: a stream abandoned
/// before EOF is finalized, which closes its tracing span.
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

/// An instance built through reflection (`reflect.Class.instantiate`) of a
/// class with a `cleanup` method is finalized like one built by a literal.
#[tokio::test]
async fn an_instance_built_through_reflection_is_finalized() {
    let output = baml_test!(
        r####"
class Resource {
  log: baml.sync.Mutex<string[]>,
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.with((mut l) -> void throws never {
        l.push("cleaned");
      });
    }
  }
}

/// baml:$trace=trace.timing
function abandon(log: baml.sync.Mutex<string[]>) -> null {
  let resource = reflect.Class.instantiate<Resource>({ "log": log.clone() });
  resource.log.with((mut l) -> void throws never {
    l.push("created");
  });
  null
}

function main() -> string[] {
  let init: string[] = [];
  let log = baml.sync.Mutex.new(move init);
  abandon(log);
  baml.sys.collect_garbage();
  log.with((mut l) -> string[] throws never { l.clone() })
}
"####
    );
    assert_eq!(strings(output.result), ["created", "cleaned"]);
}

/// Building an instance of a class with `cleanup` is an effect: the
/// collector runs the finalizer when the instance dies. An instance nothing
/// reads is still built, at every optimization level, whether the literal
/// is written in place or reached through a call the optimizer inlines.
#[tokio::test]
async fn an_instance_nothing_reads_is_still_finalized() {
    use baml_tests::engine::{OptLevel, run_test};
    let source = r####"
class Resource {
  log: baml.sync.Mutex<string[]>,
  implements baml.Cleanup {
    function cleanup(self) -> void throws never {
      self.log.with((mut l) -> void throws never {
        l.push("cleaned");
      });
    }
  }
}

function make(log: baml.sync.Mutex<string[]>) -> Resource { Resource { log: log } }

/// baml:$trace=trace.timing
function abandon(log: baml.sync.Mutex<string[]>) -> null {
  let unused = Resource { log: log };
  let _ = Resource { log: log };
  let made = make(log);
  null
}

function read_log(log: baml.sync.Mutex<string[]>) -> string[] {
  log.with((mut l) -> string[] throws never { l.clone() })
}

function main() -> string[] {
  let log = baml.sync.Mutex.new<string[]>([]);
  abandon(log);
  baml.sys.collect_garbage();
  read_log(log)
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
