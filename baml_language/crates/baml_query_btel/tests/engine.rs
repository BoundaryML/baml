//! End-to-end: real engine recordings → incremental index → SQL.
mod support;

use std::{collections::BTreeMap, path::Path, time::Duration};

use baml_query_btel::{QueryRequest, Status};
use bex_engine::ProcessStatus;
use btel_recorder::RecordingConfig;
use serde_json::{Value as Json, json};
use support::*;

fn rows(result: &baml_query_btel::QueryResult) -> Vec<Vec<Json>> {
    result.rows.clone()
}

/// Every completed invocation per function, once the process ended. A
/// future's own node shares its function's name, so only functions count.
const STATS_SQL: &str = "SELECT function_name, SUM(invocation_count) AS n FROM profiler
     WHERE node_type = 'function' GROUP BY function_name ORDER BY n DESC";

/// Application spans per name: retained calls and futures, while recording.
const SPANS_SQL: &str = "SELECT span_name, COUNT(*) AS n FROM spans WHERE span_name != 'baml.gc'
     GROUP BY span_name ORDER BY n DESC";

fn stats(index: &mut baml_query_btel::Index) -> BTreeMap<String, i64> {
    counts_of(&sql(index, STATS_SQL))
}

/// Query what is already indexed, without applying new files: a test that
/// counts every applied file must see each refresh's metrics.
fn indexed_sql(index: &mut baml_query_btel::Index, text: &str) -> baml_query_btel::QueryResult {
    let request = baml_query_btel::QueryRequest {
        sql: text.into(),
        ..baml_query_btel::QueryRequest::default()
    };
    index.query(&request).expect("indexed query")
}

fn counts_of(result: &baml_query_btel::QueryResult) -> BTreeMap<String, i64> {
    result
        .rows
        .iter()
        .map(|row| {
            (
                row[0].as_str().unwrap_or("?").to_owned(),
                row[1].as_i64().unwrap(),
            )
        })
        .collect()
}

fn expected_stats(mains: i64, crashes: i64) -> BTreeMap<String, i64> {
    let mut expected = BTreeMap::from([
        ("user.main".to_owned(), mains),
        ("user.Leaf".to_owned(), mains * 11),
        ("user.Extract".to_owned(), mains),
        ("user.Classify".to_owned(), mains),
        ("user.Validate".to_owned(), mains + crashes),
        ("user.Link".to_owned(), mains),
        (".<lambda(main, 0)>".to_owned(), mains),
        // `spawn` builds its plan through this call, which is recorded like
        // any other BAML call.
        ("baml.spawn.Plan.new".to_owned(), mains),
    ]);
    if crashes > 0 {
        expected.insert("user.crash".to_owned(), crashes);
    }
    expected
}

/// Retained calls of the captured functions, and each run's two futures.
fn expected_spans(mains: i64) -> BTreeMap<String, i64> {
    BTreeMap::from([
        ("user.main".to_owned(), mains),
        ("user.Extract".to_owned(), mains),
        ("user.Classify".to_owned(), mains),
        ("user.Validate".to_owned(), mains),
        ("user.Link".to_owned(), mains),
        (".<lambda(main, 0)>".to_owned(), mains),
    ])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn population_outcomes_include_timing_only_calls_and_recursive_errors() {
    let project = tempfile::tempdir().unwrap();
    let source = r#"
        class Failure { code int }
        function Risky(n: int) -> int throws Failure {
            if (n % 2 == 0) { throw Failure { code: n } }
            n
        }
        function Recur(n: int) -> int {
            if (n == 0) { Risky(0) } else { Recur(n - 1) }
        }
        function main(n: int) -> int {
            let i = 0;
            let sum = 0;
            while (i < n) {
                sum = sum + (Risky(i) catch (e) { Failure => 0 });
                i = i + 1;
            }
            sum + (Recur(3) catch (e) { Failure => 0 })
        }
    "#;
    let results = record_program(project.path(), source, &[], &[("main", 5)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(4))]);
    let mut index = index(project.path());
    let result = sql(
        &mut index,
        "SELECT function_name, SUM(invocation_count), SUM(return_count), SUM(error_count),
           SUM(nonpanic_error_count), SUM(panic_error_count), SUM(future_cancel_count),
           SUM(missing_count)
         FROM profiler WHERE node_type = 'function' GROUP BY function_name ORDER BY function_name",
    );
    let counts = |name, n, ok, errors| {
        vec![
            json!(name),
            json!(n),
            json!(ok),
            json!(errors),
            json!(errors),
            json!(0),
            json!(0),
            json!(0),
        ]
    };
    assert_eq!(
        result.rows,
        vec![
            counts("user.Recur", 4, 0, 4),
            counts("user.Risky", 6, 2, 4),
            counts("user.main", 1, 1, 0),
        ]
    );
    assert_eq!(result.outcome.query.values.cas_loads, 0);
    let retained = sql(
        &mut index,
        "SELECT COUNT(*) FROM spans WHERE span_name = 'user.Risky'",
    );
    assert!(
        retained.rows[0][0].as_u64().unwrap() < 6,
        "the profiler includes timing-only calls"
    );
    // Direct recursion folds into one node: 1 call and 3 re-entries.
    let recursive = sql(
        &mut index,
        "SELECT invocation_count, error_count FROM profiler WHERE function_name = 'user.Recur'",
    );
    assert_eq!(recursive.rows, vec![vec![json!(4), json!(4)]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acceptance_queries_answer_from_real_recordings() {
    let project = tempfile::tempdir().unwrap();
    record(project.path(), &[(1, "ann"), (7, "bob"), (1, "ann")]).await;
    let mut index = index(project.path());

    let processes = sql(
        &mut index,
        "SELECT status, host, baml_version IS NOT NULL, status_history[1]['status']
         FROM processes",
    );
    assert_eq!(
        processes.rows,
        vec![vec![
            json!("error"),
            json!("unknown"),
            json!(1),
            json!("error")
        ]],
        "the host recorded how the process ended"
    );
    assert!(
        !processes.outcome.unsealed,
        "shutdown writes the end marker"
    );
    assert_eq!(processes.outcome.status, Status::Complete);

    let roots = sql(
        &mut index,
        "SELECT span_name, status, duration > 0, start_time < end_time FROM spans
         WHERE span_type = 'future' AND parent_span_id IS NULL AND span_name != 'baml.gc'
         ORDER BY start_time",
    );
    let run = |name, status| vec![json!(name), json!(status), json!(1), json!(1)];
    assert_eq!(
        rows(&roots),
        vec![
            run("user.main", "return"),
            run("user.main", "return"),
            run("user.main", "return"),
            run("user.crash", "user_error"),
        ]
    );
    assert_eq!(stats(&mut index), expected_stats(3, 1));

    let names = sql(
        &mut index,
        "SELECT span_id, output_value['items'][0]['name'] AS name FROM spans
         WHERE status = 'return' AND span_name = 'user.Extract' ORDER BY start_time",
    );
    assert_eq!(
        column(&names, "name"),
        vec![&json!("ann-item"), &json!("bob-item"), &json!("ann-item")]
    );
    assert_eq!(names.columns[1].column_type, "baml_value");

    let adults = sql(
        &mut index,
        "SELECT c.span_name FROM spans c WHERE c.input_args['customer']['age'] >= 25
         ORDER BY c.start_time",
    );
    assert_eq!(
        column(&adults, "span_name"),
        vec![
            &json!("user.Extract"),
            &json!("user.Classify"),
            &json!("user.Validate")
        ]
    );

    // Named inputs, enum and int outputs, captured errors, missing paths.
    let typed = sql(
        &mut index,
        "SELECT span_name, input_args['customer']['name'] AS who, input_args['count'] AS count,
           output_value AS result, error_value['error']['reason'] AS reason,
           output_value['nope'] AS missing
         FROM spans WHERE input_args['customer']['name'] = 'bob' ORDER BY start_time",
    );
    assert_eq!(column(&typed, "who"), vec![&json!("bob"); 3]);
    assert_eq!(column(&typed, "count")[0], &json!(8));
    let results = column(&typed, "result");
    assert_eq!(results[0]["$class"], json!("user.Order"));
    assert_eq!(results[0]["items"].as_array().map(Vec::len), Some(8));
    assert_eq!(results[1], &json!("Premium"));
    assert_eq!(results[2], &json!(27));
    assert_eq!(column(&typed, "missing"), vec![&Json::Null; 3]);
    assert_eq!(
        typed.outcome.status,
        Status::Complete,
        "missing paths are not unavailability"
    );
    let errors = sql(
        &mut index,
        "SELECT error_value['error']['code'] AS code, error_value['error']['reason'] AS reason,
           error_value['stack_trace']['frames'][0]['function_name'] AS thrown_in
         FROM spans WHERE status = 'user_error' AND span_type = 'function'",
    );
    assert_eq!(errors.rows.len(), 3);
    assert!(
        errors
            .rows
            .iter()
            .all(|r| r[0] == json!(42) && r[1] == json!("too young")),
        "{:?}",
        errors.rows
    );

    // Aliases, a CTE, and a name reused across scopes.
    let cte = sql(
        &mut index,
        "WITH x AS (SELECT c.span_id AS id, c.input_args AS a, c.span_name FROM spans c
           WHERE c.span_name = 'user.Extract')
         SELECT a['customer']['name'] AS name, a['count'] AS n FROM x
         WHERE EXISTS (SELECT 1 FROM spans x WHERE x.output_value = 'Premium')
         ORDER BY n DESC",
    );
    assert_eq!(
        rows(&cte),
        vec![
            vec![json!("bob"), json!(8)],
            vec![json!("ann"), json!(2)],
            vec![json!("ann"), json!(2)]
        ]
    );
    // Comparisons do not coerce: the text '27' is not the int 27.
    let coercion = sql(
        &mut index,
        "SELECT COUNT(*) AS n, SUM(output_value = 27) AS as_int, SUM(output_value = '27') AS as_text
         FROM spans WHERE span_name = 'user.Validate' AND status = 'return'",
    );
    assert_eq!(rows(&coercion), vec![vec![json!(1), json!(1), json!(0)]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metadata_queries_read_no_cas_and_repeated_paths_share_hydration() {
    let project = tempfile::tempdir().unwrap();
    record(project.path(), &[(1, "ann"), (7, "bob"), (1, "ann")]).await;
    let mut index = index(project.path());
    for query in [
        "SELECT span_id, span_name, status, duration, span_reason FROM spans",
        "SELECT process_id, status, command FROM processes",
        STATS_SQL,
        "SELECT COUNT(output_value) FROM spans",
    ] {
        let result = sql(&mut index, query);
        assert_eq!(result.outcome.query.values.cas_loads, 0, "{query}");
        assert_eq!(result.outcome.query.values.value_evaluations, 0, "{query}");
    }
    let repeated = sql(
        &mut index,
        "SELECT input_args['customer']['name'], input_args['customer']['age'], input_args['count']
         FROM spans WHERE span_name = 'user.Extract' AND input_args['customer']['age'] > 0",
    );
    let values = &repeated.outcome.query.values;
    assert_eq!(repeated.rows.len(), 3);
    // ann's repeated inputs share one blob: each of the two decoded once.
    assert_eq!(values.cas_loads, 2, "each blob decoded once per query");
    // Every other evaluation (the WHERE path, each projected path and its
    // kind column) is served from the blob cache or, for an identical
    // handle, the result cache.
    assert!(values.value_evaluations > 3 * 4);
    assert_eq!(
        values.value_evaluations,
        values.cas_loads + values.cas_cache_hits + values.result_cache_hits
    );
    // A fresh query starts with an empty cache.
    let again = sql(
        &mut index,
        "SELECT input_args['count'] FROM spans WHERE span_name = 'user.Extract'",
    );
    assert_eq!(again.outcome.query.values.cas_loads, 2);
}

fn btel_files(project: &Path) -> usize {
    let recordings = project.join(".baml/btel/recordings");
    std::fs::read_dir(recordings)
        .map(|dirs| {
            dirs.flatten()
                .flat_map(|dir| {
                    std::fs::read_dir(dir.path())
                        .into_iter()
                        .flatten()
                        .flatten()
                })
                .filter(|f| f.path().extension().is_some_and(|e| e == "btel"))
                .count()
        })
        .unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reopening_over_unchanged_recordings_decodes_no_files() {
    let project = tempfile::tempdir().unwrap();
    // Many small files: seal after every processed batch.
    let engine = engine(
        project.path(),
        RecordingConfig {
            target_bytes: std::num::NonZeroUsize::new(1).unwrap(),
            ..RecordingConfig::default()
        },
    );
    for i in 0..4 {
        run_main(&engine, i, "ann").await;
    }
    engine.record_process_exit(ProcessStatus::Success);
    engine.shutdown().await;
    let files = btel_files(project.path());
    assert!(files > 4, "expected many files, found {files}");

    let mut first = index(project.path());
    let created = first.refresh().unwrap();
    assert!(created.schema_rebuilt, "the first query creates the index");
    assert_eq!(created.files_decoded, files);
    assert_eq!(created.files_applied, files);
    drop(first);
    for _ in 0..3 {
        let mut reopened = index(project.path());
        let metrics = reopened.refresh().unwrap();
        assert!(!metrics.schema_rebuilt);
        assert_eq!(metrics.files_decoded, 0);
        assert_eq!(metrics.files_unchanged, files);
        assert_eq!(
            metrics.transactions, 0,
            "an unchanged source writes nothing"
        );
        assert_eq!(stats(&mut reopened), expected_stats(4, 0));
    }
}

async fn wait_for_files(project: &Path, more_than: usize) -> usize {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let count = btel_files(project);
            if count > more_than {
                return count;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("recording publishes a new file")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_recording_applies_each_new_file_exactly_once() {
    let project = tempfile::tempdir().unwrap();
    let engine = engine(
        project.path(),
        RecordingConfig {
            flush_interval_duration: Duration::from_millis(10),
            ..RecordingConfig::default()
        },
    );
    let mut index = index(project.path());
    let mut applied = 0;
    for round in 1..=4_i64 {
        let before = btel_files(project.path());
        run_main(&engine, round, "live").await;
        wait_for_files(project.path(), before).await;
        // The deadline flush may publish in more than one file; wait until
        // this round's spans are all indexed.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let metrics = index.refresh().unwrap();
            applied += metrics.files_applied;
            assert_eq!(
                metrics.files_decoded,
                metrics.files_applied + metrics.files_rejected,
                "only new files are decoded"
            );
            let totals = counts_of(&indexed_sql(&mut index, SPANS_SQL));
            if totals == expected_spans(round) {
                break;
            }
            assert!(
                totals.get("user.main").copied().unwrap_or(0) <= round,
                "counts never exceed the work done: {totals:?}"
            );
            assert!(
                std::time::Instant::now() < deadline,
                "round {round} never indexed"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The process is still running: no profiler yet.
        let running = indexed_sql(
            &mut index,
            "SELECT p.status, (SELECT COUNT(*) FROM profiler) FROM processes p",
        );
        assert_eq!(running.rows, vec![vec![json!("running"), json!(0)]]);
    }
    engine.record_process_exit(ProcessStatus::Success);
    engine.shutdown().await;
    applied += index.refresh().unwrap().files_applied;
    let process = sql(&mut index, "SELECT status FROM processes");
    assert_eq!(process.rows[0][0], json!("success"));
    assert!(!process.outcome.unsealed);
    assert_eq!(applied, btel_files(project.path()));
    assert_eq!(stats(&mut index), expected_stats(4, 0));
    let ledger: i64 = index
        .connection()
        .query_row("SELECT COUNT(*) FROM ledger", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        usize::try_from(ledger).unwrap(),
        applied,
        "one ledger row per applied file"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_first_queries_share_one_index_without_duplicates() {
    let project = tempfile::tempdir().unwrap();
    let engine = engine(
        project.path(),
        RecordingConfig {
            target_bytes: std::num::NonZeroUsize::new(1).unwrap(),
            ..RecordingConfig::default()
        },
    );
    for i in 0..3 {
        run_main(&engine, i, "ann").await;
    }
    engine.record_process_exit(ProcessStatus::Success);
    engine.shutdown().await;
    let files = btel_files(project.path());
    let path = project.path().to_owned();
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || {
                let mut index = index(&path);
                let result = index
                    .refresh_and_query(&QueryRequest {
                        sql: STATS_SQL.into(),
                        ..QueryRequest::default()
                    })
                    .unwrap();
                (result.outcome.refresh.unwrap(), result.rows)
            })
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let applied: usize = results.iter().map(|(m, _)| m.files_applied).sum();
    assert_eq!(applied, files, "each file applied by exactly one process");
    let rebuilt = results.iter().filter(|(m, _)| m.schema_rebuilt).count();
    assert_eq!(rebuilt, 1, "exactly one process creates the index");
    let first = &results[0].1;
    assert!(
        results.iter().all(|(_, rows)| rows == first),
        "every reader sees the full answer"
    );
    assert_eq!(stats(&mut index(&path)), expected_stats(3, 0));
}

/// Each `ai.Client.invoke` is a span carrying the usage of the calls it made,
/// and every span above it totals them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_invoke_is_a_span_with_its_own_usage() {
    let project = tempfile::tempdir().unwrap();
    let source = r##"
        class Canned {
            server: baml.http.Server,
            body: string,

            function handle(self, req: baml.http.ServerRequest) -> baml.http.Response {
                baml.http.Response.new(200, { "content-type": "application/json" }, self.body.to_utf8())
            }
        }

        function Summarize(text: string) -> string {
            client: "anthropic/claude-opus-5-5"
            prompt: `Summarize ${text}`
        }

        function Ask(base_url: string, text: string) -> string {
            let cl = anthropic.Client.new(
                model = "claude-opus-5-5",
                api_key = "test-key",
                base_url = base_url,
            );
            ai.Agent.new(client = cl).run(Summarize@spec(text)).value
        }

        // Two steps on one thread, neither a span of its own.
        function Group(base_url: string) -> string {
            Ask(base_url, "facts")
        }

        function Draft(base_url: string) -> string {
            Ask(base_url, "a draft")
        }

        function main(n: int) -> int {
            let server = Canned {
                server: baml.http.Server.bind("127.0.0.1:0"),
                body: `{"id":"m","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"short"}],"stop_reason":"end_turn","usage":{"input_tokens":900,"output_tokens":30,"cache_read_input_tokens":200,"cache_creation_input_tokens":100}}`,
            };
            let task = spawn { server.server.serve(server.handle) };
            let url = "http://" + server.server.addr();
            let facts = Group(url);
            let draft = Draft(url);
            task.cancel();
            facts.length() + draft.length()
        }
    "##;
    let results = record_program(project.path(), source, &[], &[("main", 0)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(10))]);
    let mut index = index(project.path());
    // Each invoke sits under the Summarize operation it ran for; the root
    // call has no usage of its own but totals both.
    let invokes = sql(
        &mut index,
        "SELECT s.span_name, parent.span_name, s.self_usage[0]['model'],
           s.self_usage[0]['calls'], s.self_usage[0]['input_tokens'],
           s.total_usage = s.self_usage
         FROM spans s JOIN spans parent ON parent.span_id = s.parent_span_id
         WHERE s.self_usage[0] IS NOT NULL",
    );
    let invoke = vec![
        json!("anthropic.<(anthropic.Client as ai.Client)>.invoke"),
        json!("user.Summarize"),
        json!("claude-opus-5-5"),
        json!(1),
        json!(900),
        json!(1),
    ];
    assert_eq!(invokes.rows, vec![invoke.clone(), invoke]);
    assert_eq!(
        usage(&mut index, "user.main"),
        vec![json!([]), json!(2), json!(1800)]
    );
    assert_eq!(input_tokens(&mut index), json!(1800));
}

/// A streamed turn's usage lands on its settle span when the stream ends,
/// cache reads and writes included, as for a non-streamed turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streamed_usage_keeps_the_cache_split() {
    let project = tempfile::tempdir().unwrap();
    let source = r##"
        class Sse {
            server: baml.http.Server,
            events: string[],

            function handle(self, req: baml.http.ServerRequest) -> baml.http.Response {
                let resp = baml.http.Response.new_streaming(200, { "content-type": "text/event-stream" });
                let events = self.events;
                spawn {
                    for (let event in events) {
                        resp.write((event + "\n\n").to_utf8());
                    }
                    resp.end();
                    null
                };
                resp
            }
        }

        function sse(name: string, data: string) -> string {
            "event: " + name + "\ndata: " + data
        }

        function Summarize(text: string) -> string {
            client: "anthropic/claude-opus-5-5"
            prompt: `Summarize ${text}`
        }

        function Stream(base_url: string) -> string {
            let cl = anthropic.Client.new(
                model = "claude-opus-5-5",
                api_key = "test-key",
                base_url = base_url,
            );
            ai.stream.from_spec<string>(Summarize@spec("hi"), client = cl).final()
        }

        function main(n: int) -> int {
            let server = Sse {
                server: baml.http.Server.bind("127.0.0.1:0"),
                events: [
                    sse("message_start", `{"type":"message_start","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":900,"cache_read_input_tokens":200,"cache_creation_input_tokens":100}}}`),
                    sse("content_block_start", `{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}`),
                    sse("content_block_delta", `{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"short"}}`),
                    sse("message_delta", `{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":30}}`),
                    sse("message_stop", `{"type":"message_stop"}`),
                ],
            };
            let task = spawn { server.server.serve(server.handle) };
            let text = Stream("http://" + server.server.addr(), $trace = trace.span());
            task.cancel();
            text.length()
        }
    "##;
    let results = record_program(project.path(), source, &[], &[("main", 0)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(5))]);
    let mut index = index(project.path());
    let settled = sql(
        &mut index,
        "SELECT s.span_name, parent.span_name, s.self_usage[0]['model'],
           s.self_usage[0]['calls'], s.self_usage[0]['input_tokens'],
           s.self_usage[0]['output_tokens'], s.self_usage[0]['cache_read_tokens'],
           s.self_usage[0]['cache_write_tokens']
         FROM spans s JOIN spans parent ON parent.span_id = s.parent_span_id
         WHERE s.self_usage[0] IS NOT NULL",
    );
    assert_eq!(
        settled.rows,
        vec![vec![
            json!("ai.stream.TurnStream._settle"),
            json!("user.Summarize"),
            json!("claude-opus-5-5"),
            json!(1),
            json!(900),
            json!(30),
            json!(200),
            json!(100)
        ]]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT request.future_id = owner.future_id FROM spans request
         JOIN spans owner ON request.parent_span_id = owner.span_id
         WHERE request.span_type = 'network_span' AND owner.span_type = 'function' AND owner.span_name = 'user.Summarize'"
        )
        .rows,
        vec![vec![json!(1)]]
    );
    assert_eq!(
        sql(
            &mut index,
            "WITH RECURSIVE ancestry(child, ancestor) AS (
            SELECT span_id, parent_span_id FROM spans
            UNION ALL
            SELECT a.child, s.parent_span_id FROM ancestry a
              JOIN spans s ON s.span_id = a.ancestor
            WHERE s.parent_span_id IS NOT NULL
         )
         SELECT count(*) FROM spans child JOIN ancestry a ON a.child = child.span_id
         JOIN spans owner ON a.ancestor = owner.span_id
         WHERE child.span_type = 'future' AND owner.span_type = 'function' AND owner.span_name = 'user.Summarize'"
        )
        .rows,
        vec![vec![json!(0)]]
    );
    assert_eq!(
        usage(&mut index, "user.Stream"),
        vec![json!([]), json!(1), json!(900)]
    );
    assert_eq!(input_tokens(&mut index), json!(900));
}

/// A streamed LLM function owns one `Summarize` operation through final parsing.
/// The HTTP evidence is below it; `Summarize@stream` is only a forwarding entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streamed_llm_function_is_its_own_span() {
    let project = tempfile::tempdir().unwrap();
    let source = r##"
        class Sse {
            server: baml.http.Server,
            events: string[],

            function handle(self, req: baml.http.ServerRequest) -> baml.http.Response {
                let resp = baml.http.Response.new_streaming(200, { "content-type": "text/event-stream" });
                let events = self.events;
                spawn {
                    for (let event in events) {
                        resp.write((event + "\n\n").to_utf8());
                    }
                    resp.end();
                    null
                };
                resp
            }
        }

        function sse(name: string, data: string) -> string {
            "event: " + name + "\ndata: " + data
        }

        function Summarize(text: string) -> string {
            client: "anthropic/claude-opus-5-5"
            prompt: `Summarize ${text}`
        }

        function main(n: int) -> int {
            let server = Sse {
                server: baml.http.Server.bind("127.0.0.1:0"),
                events: [
                    sse("message_start", `{"type":"message_start","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":900}}}`),
                    sse("content_block_start", `{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}`),
                    sse("content_block_delta", `{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"short"}}`),
                    sse("message_delta", `{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":30}}`),
                    sse("message_stop", `{"type":"message_stop"}`),
                ],
            };
            let task = spawn { server.server.serve(server.handle) };
            let cl = anthropic.Client.new(
                model = "claude-opus-5-5",
                api_key = "test-key",
                base_url = "http://" + server.server.addr(),
            );
            let text = Summarize@stream("hi", client = cl).final();
            task.cancel();
            text.length()
        }
    "##;
    let results = record_program(project.path(), source, &[], &[("main", 0)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(5))]);
    let mut index = index(project.path());
    let spans = sql(
        &mut index,
        "SELECT s.span_type, parent.span_type, parent.span_name, grandparent.span_name,
           parent.input_args['text']
         FROM spans s JOIN spans parent ON parent.span_id = s.parent_span_id
         JOIN spans grandparent ON grandparent.span_id = parent.parent_span_id
         WHERE s.span_type = 'network_span'",
    );
    assert_eq!(
        spans.rows,
        vec![vec![
            json!("network_span"),
            json!("function"),
            json!("user.Summarize"),
            json!("user.main"),
            json!("hi"),
        ]]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT output_value, status FROM spans WHERE span_type = 'function' AND span_name = 'user.Summarize'",
        )
        .rows,
        vec![vec![json!("short"), json!("return")]],
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT count(*) FROM spans WHERE span_type = 'function' AND span_name = 'user.Summarize@stream'",
        )
        .rows,
        vec![vec![json!(0)]],
    );
}

/// `OpenAI` chat (a whole body, and a stream with `include_usage`) and a
/// responses stream, through the stdlib clients: each invoke or settle span
/// carries the usage its response reported.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openai_usage_reaches_its_invoke_and_settle_spans() {
    let project = tempfile::tempdir().unwrap();
    let source = r##"
        class OpenAi {
            server: baml.http.Server,
            chat: string,
            chat_stream: string[],
            responses_stream: string[],

            function handle(self, req: baml.http.ServerRequest) -> baml.http.Response {
                if (req.url.includes("/chat/completions") && !req.body.includes("\"stream\":true")) {
                    return baml.http.Response.new(200, { "content-type": "application/json" }, self.chat.to_utf8());
                }
                let events = if (req.url.includes("/responses")) { self.responses_stream } else { self.chat_stream };
                let resp = baml.http.Response.new_streaming(200, { "content-type": "text/event-stream" });
                spawn {
                    for (let event in events) {
                        resp.write((event + "\n\n").to_utf8());
                    }
                    resp.end();
                    null
                };
                resp
            }
        }

        function Echo(text: string) -> string {
            client: "openai/gpt-4o-mini"
            prompt: `Echo ${text}`
        }

        function Chat(base_url: string) -> string {
            let cl = openai.ChatClient.new(model = "gpt-6-sol", api_key = "test-key", base_url = base_url);
            ai.Agent.new(client = cl).run(Echo@spec("hi")).value
        }

        function ChatStream(base_url: string) -> string {
            let cl = openai.ChatClient.new(model = "gpt-6-sol", api_key = "test-key", base_url = base_url);
            ai.stream.from_spec<string>(Echo@spec("hi"), client = cl).final()
        }

        function ResponsesStream(base_url: string) -> string {
            let cl = openai.ResponsesClient.new(model = "gpt-6-sol", api_key = "test-key", base_url = base_url);
            ai.stream.from_spec<string>(Echo@spec("hi"), client = cl).final()
        }

        function main(n: int) -> int {
            let usage = `"usage":{"prompt_tokens":1200,"completion_tokens":300,"total_tokens":1500,"prompt_tokens_details":{"cached_tokens":200},"completion_tokens_details":{"reasoning_tokens":100}}`;
            let chunk = `{"id":"c","object":"chat.completion.chunk","model":"gpt-6-sol-2026-08-01",`;
            let response = `"id":"r","model":"gpt-6-sol-2026-08-01","output":[{"type":"message","content":[{"type":"output_text","text":"short"}]}]`;
            let server = OpenAi {
                server: baml.http.Server.bind("127.0.0.1:0"),
                chat: `{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"gpt-6-sol-2026-08-01","choices":[{"index":0,"message":{"role":"assistant","content":"short","refusal":null},"finish_reason":"stop"}],` + usage + `}`,
                chat_stream: [
                    "data: " + chunk + `"choices":[{"index":0,"delta":{"role":"assistant","content":"short"}}]}`,
                    "data: " + chunk + `"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}`,
                    "data: " + chunk + `"choices":[],` + usage + `}`,
                    "data: [DONE]",
                ],
                responses_stream: [
                    "event: response.created\ndata: " + `{"type":"response.created","response":{"id":"r","status":"in_progress","model":"gpt-6-sol-2026-08-01"}}`,
                    "event: response.output_text.delta\ndata: " + `{"type":"response.output_text.delta","item_id":"msg_1","delta":"short"}`,
                    "event: response.completed\ndata: " + `{"type":"response.completed","response":{"status":"completed",` + response + `,"usage":{"input_tokens":1200,"input_tokens_details":{"cached_tokens":200},"output_tokens":300,"output_tokens_details":{"reasoning_tokens":100},"total_tokens":1500}}}`,
                ],
            };
            let task = spawn { server.server.serve(server.handle) };
            let url = "http://" + server.server.addr() + "/v1";
            let chat = Chat(url);
            let streamed = ChatStream(url);
            let responses = ResponsesStream(url);
            task.cancel();
            chat.length() + streamed.length() + responses.length()
        }
    "##;
    let results = record_program(project.path(), source, &[], &[("main", 0)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(15))]);
    let mut index = index(project.path());
    let spans = sql(
        &mut index,
        "SELECT s.span_name, s.self_usage[0]['model'], s.self_usage[0]['calls'],
           s.self_usage[0]['input_tokens'], s.self_usage[0]['output_tokens'],
           s.self_usage[0]['cache_read_tokens'], s.self_usage[0]['cache_write_tokens'],
           s.self_usage[0]['reasoning_tokens']
         FROM spans s WHERE s.self_usage[0] IS NOT NULL ORDER BY s.start_time",
    );
    // 1000 fresh input, 200 cached, 300 output, 100 of them reasoning, each
    // under the model the response named.
    let entry = |name: &str, model: &str| {
        vec![
            json!(name),
            json!(model),
            json!(1),
            json!(1000),
            json!(300),
            json!(200),
            Json::Null,
            json!(100),
        ]
    };
    assert_eq!(
        spans.rows,
        vec![
            entry(
                "openai.<(openai.ChatClient as ai.Client)>.invoke",
                "gpt-6-sol-2026-08-01"
            ),
            entry("ai.stream.TurnStream._settle", "gpt-6-sol-2026-08-01"),
            entry("ai.stream.TurnStream._settle", "gpt-6-sol-2026-08-01"),
        ]
    );
    // The root totals all three, the Responses call apart from the two Chat
    // calls: one model name, two providers.
    let main = sql(
        &mut index,
        "SELECT total_usage[0]['provider'], total_usage[0]['model'], total_usage[0]['calls'],
           total_usage[1]['provider'], total_usage[1]['model'], total_usage[1]['calls'],
           total_usage[2]
         FROM spans WHERE span_name = 'user.main'",
    );
    assert_eq!(
        main.rows,
        vec![vec![
            json!("openai"),
            json!("gpt-6-sol-2026-08-01"),
            json!(1),
            json!("openai-chat"),
            json!("gpt-6-sol-2026-08-01"),
            json!(2),
            Json::Null
        ]]
    );
}

/// `[self_usage, calls, input_tokens]` of the span named `name`, the last two
/// from its total's first model.
fn usage(index: &mut baml_query_btel::Index, name: &str) -> Vec<Json> {
    sql(
        index,
        &format!(
            "SELECT self_usage, total_usage[0]['calls'], total_usage[0]['input_tokens']
             FROM spans WHERE span_name = '{name}'"
        ),
    )
    .rows
    .remove(0)
}

/// Input tokens summed over every span's own usage (one model each here):
/// what a whole run used, with nothing counted twice.
fn input_tokens(index: &mut baml_query_btel::Index) -> Json {
    sql(
        index,
        "SELECT sum(self_usage[0]['input_tokens']) FROM spans",
    )
    .rows[0][0]
        .clone()
}

/// An invoke that is not a span charges its usage to the owned operation
/// it ran under: the operation totals it, and has none of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_invokes_usage_reaches_its_owned_operation() {
    let project = tempfile::tempdir().unwrap();
    let source = r#"
        class Probe {
            implements ai.Client {
                function requested_model(self) -> string {
                    "claude-opus-5-5"
                }
                function provider(self) -> string {
                    "test"
                }

                function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
                    baml.http.Request { method: "POST", url: "https://probe.invalid", headers: {}, body: "" }
                }

                function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
                    ai.internal.with_own_call(
                        ai.ModelTurn {
                            calls: [],
                            child_turns: [],
                            content: [ai.content.Text { text: "\"short\"" }],
                            stop_reason: ai.content.StopReason.Complete,
                        },
                        ai.events.ModelCall {
                            resolved_model: ai.events.ModelKey { provider: "anthropic", model: "claude-opus-5-5" },
                            usage: null,
                            timing: ai.events.Timing { start_time: null, duration: null, ttft: null },
                            http_request: null,
                            http_response: null,
                            sse_responses: null,
                        },
                        ai.events.Usage { input_tokens: 900, output_tokens: 30 },
                        "claude-opus-5-5",
                        null,
                    )
                }
            }
        }

        function Summarize(text: string) -> string {
            client: "anthropic/claude-opus-5-5"
            prompt: `Summarize ${text}`
        }

        function main(n: int) -> int {
            let spec = Summarize@spec("hi");
            let input = ai.ModelTurnInput {
                prompt: spec.prompt_template,
                journal: ai.Journal.new(spec),
                toolbox: spec.tools(),
                output_type: spec.output_type(),
            };
            let span = trace.start_span("op");
            let turn = span.run(() -> {
                Probe {}.invoke(input, $trace = trace.hidden())
            });
            span.finish(turn.content.length());
            turn.content.length()
        }
    "#;
    let results = record_program(project.path(), source, &[], &[("main", 0)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(1))]);
    let mut index = index(project.path());
    assert_eq!(
        sql(
            &mut index,
            "SELECT count(*) FROM spans WHERE span_name LIKE '%Probe%'"
        )
        .rows,
        vec![vec![json!(0)]],
        "the invoke is hidden"
    );
    assert_eq!(
        usage(&mut index, "op"),
        vec![json!([]), json!(1), json!(900)]
    );
    assert_eq!(
        usage(&mut index, "user.main"),
        vec![json!([]), json!(1), json!(900)]
    );
}

/// Panics, future names and sysop time, as the engine records them. A model
/// client that makes no HTTP request still has its usage on its invoke span.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn panics_names_and_sysop_time_reach_the_tables() {
    let project = tempfile::tempdir().unwrap();
    let source = r#"
        const DefaultClient = openai.ResponsesClient.new(
            model = "gpt-4o-mini",
            api_key = "test-key",
            base_url = "http://localhost:1234",
        );

        class Probe {
            implements ai.Client {
                function requested_model(self) -> string {
                    "claude-opus-5-5"
                }
                function provider(self) -> string {
                    "test"
                }

                function render(self, input: ai.ModelTurnInput) -> baml.http.Request {
                    baml.http.Request { method: "POST", url: "https://probe.invalid", headers: {}, body: "" }
                }

                function invoke(self, input: ai.ModelTurnInput) -> ai.ModelTurn {
                    ai.internal.with_own_call(
                        ai.ModelTurn {
                            calls: [],
                            child_turns: [],
                            content: [ai.content.Text { text: "\"short\"" }],
                            stop_reason: ai.content.StopReason.Complete,
                        },
                        ai.events.ModelCall {
                            resolved_model: ai.events.ModelKey { provider: "anthropic", model: "claude-opus-5-5" },
                            usage: null,
                            timing: ai.events.Timing { start_time: null, duration: null, ttft: null },
                            http_request: null,
                            http_response: null,
                            sse_responses: null,
                        },
                        ai.events.Usage {
                            input_tokens: 1200,
                            output_tokens: 30,
                            cached_input_tokens: 200,
                            reasoning_tokens: null,
                            cache_write_input_tokens: 100,
                            uncached_input_tokens: 900,
                        },
                        "claude-opus-5-5",
                        null,
                    )
                }
            }
        }

        function Summarize(text: string) -> string {
            client: DefaultClient
            prompt: `Summarize ${text}`
        }

        function Step() -> string {
            ai.Agent.new(client = Probe {}).run(Summarize@spec("hi")).value
        }

        function Boom() -> int {
            let xs: int[] = [];
            xs[1]
        }

        function Read() -> int {
            let text = baml.fs.read("/nonexistent/baml/query/test") catch_all (e) {
                _ => ""
            };
            text.length()
        }

        function main(n: int) -> int {
            let reader = spawn "reader" { Read() };
            let read = await reader;
            let step = Step($trace = trace.span());
            let boom = Boom($trace = trace.span()) catch_all_panics (e) {
                _ => 0
            };
            read + step.length() + boom
        }
    "#;
    let results = record_program(project.path(), source, &[], &[("main", 0)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(5))]);
    let mut index = index(project.path());
    assert_eq!(
        usage(&mut index, "user.Step"),
        vec![json!([]), json!(1), json!(900)]
    );
    assert_eq!(input_tokens(&mut index), json!(900));
    let statuses = sql(
        &mut index,
        "SELECT span_name, status FROM spans WHERE span_name IN ('user.Boom', 'reader')
         ORDER BY span_name",
    );
    assert_eq!(
        statuses.rows,
        vec![
            vec![json!("reader"), json!("return")],
            vec![json!("user.Boom"), json!("panic_error")],
        ]
    );
    let io = sql(
        &mut index,
        "SELECT io_self_time > 0, io_total_time >= io_self_time, panic_error_count
         FROM profiler WHERE function_name IN ('user.Read', 'user.Boom') ORDER BY function_name",
    );
    assert_eq!(
        io.rows,
        vec![
            vec![json!(0), json!(1), json!(1)],
            vec![json!(1), json!(1), json!(0)],
        ]
    );
}

/// A future spawned behind a full `Limit` is scheduled when it is spawned and
/// starts when it is admitted: its span and its profiler node count only the
/// time it ran. A cancellation is the future's own outcome; a function it
/// interrupted never finished, so it is missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn futures_record_when_they_were_scheduled_and_started() {
    let project = tempfile::tempdir().unwrap();
    let source = r##"
        function work(ms: int) -> int {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
            ms
        }

        class Flag {
            set: bool,
        }

        // Sets `started` once it runs, then works until it is cancelled.
        function until_cancelled(started: Flag) -> int {
            started.set = true;
            work(5000)
        }

        function main(n: int) -> int {
            let one = baml.sync.Semaphore.new(1);
            let first = spawn with one { work(200) };
            // Waits for `first` to finish.
            let second = spawn with one { work(100) };
            // Cancelled while it waits.
            let token = baml.spawn.CancelToken.new();
            let queued = spawn with one, token { work(1) };
            let _ = token.cancel();
            // Cancelled while it runs: only once it has started.
            let stop = baml.spawn.CancelToken.new();
            let started = Flag { set: false };
            let running = spawn with stop { until_cancelled(started) };
            while (!started.set) {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            }
            let _ = stop.cancel();
            (await baml.future.all_settled([first, second, queued, running])).length()
        }
    "##;
    let results = record_program(project.path(), source, &[], &[("main", 0)]).await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(4))]);
    let mut index = index(project.path());
    let futures = sql(
        &mut index,
        "SELECT span_name, status, scheduled_time, start_time, end_time, duration
         FROM spans WHERE span_type = 'future' AND span_name LIKE '.<lambda(main, %'
         ORDER BY span_name",
    )
    .rows;
    let [first, second, queued, running] = futures.as_slice() else {
        panic!("four futures: {futures:?}");
    };
    let status: Vec<&Json> = futures.iter().map(|row| &row[1]).collect();
    assert_eq!(
        status,
        [
            &json!("return"),
            &json!("return"),
            &json!("cancel_error"),
            &json!("cancel_error")
        ]
    );
    let text = |row: &[Json], column: usize| row[column].as_str().unwrap().to_owned();
    let nanos = |row: &[Json]| row[5].as_i64().unwrap();
    // `second` was scheduled at once and started once `first` was done; its
    // duration is its own 100 ms run, not the 200 ms wait before it.
    assert!(text(second, 2) < text(second, 3));
    assert!(text(second, 3) >= text(first, 4));
    assert!(nanos(second) >= 100_000_000, "{second:?}");
    assert!(nanos(second) < nanos(first), "{first:?} {second:?}");
    // `queued` never ran: it starts and ends when it was cancelled.
    assert!(text(queued, 2) <= text(queued, 3));
    assert_eq!(text(queued, 3), text(queued, 4));
    assert_eq!(nanos(queued), 0);
    assert!(text(running, 2) <= text(running, 3));
    // A function span has no scheduled time.
    let functions = sql(
        &mut index,
        "SELECT count(*) FROM spans WHERE span_type = 'function' AND scheduled_time IS NOT NULL",
    );
    assert_eq!(functions.rows, vec![vec![json!(0)]]);

    let nodes = sql(
        &mut index,
        "SELECT node_type, function_name, invocation_count, return_count, future_cancel_count,
           error_count, missing_count
         FROM profiler WHERE function_name LIKE '.<lambda(main, %' AND node_type = 'future'
         ORDER BY function_name",
    );
    assert_eq!(
        nodes.rows,
        vec![
            vec![
                json!("future"),
                json!(".<lambda(main, 0)>"),
                json!(1),
                json!(1),
                json!(0),
                json!(0),
                json!(0)
            ],
            vec![
                json!("future"),
                json!(".<lambda(main, 1)>"),
                json!(1),
                json!(1),
                json!(0),
                json!(0),
                json!(0)
            ],
            vec![
                json!("future"),
                json!(".<lambda(main, 2)>"),
                json!(1),
                json!(0),
                json!(1),
                json!(0),
                json!(0)
            ],
            vec![
                json!("future"),
                json!(".<lambda(main, 3)>"),
                json!(1),
                json!(0),
                json!(1),
                json!(0),
                json!(0)
            ],
        ]
    );
    // The calls the cancellation interrupted never finished.
    let interrupted = sql(
        &mut index,
        "SELECT c.function_name, c.invocation_count, c.return_count, c.future_cancel_count,
           c.missing_count
         FROM profiler c
         JOIN profiler p ON p.profiler_node_id = c.parent_profiler_node_id
         WHERE c.function_name = 'user.until_cancelled'
            OR (c.function_name = 'user.work' AND p.function_name = 'user.until_cancelled')
         ORDER BY c.function_name",
    );
    assert_eq!(
        interrupted.rows,
        vec![
            vec![
                json!("user.until_cancelled"),
                json!(1),
                json!(0),
                json!(0),
                json!(1)
            ],
            vec![json!("user.work"), json!(1), json!(0), json!(0), json!(1)],
        ]
    );
    // Only the run counts: `second`'s node holds its 100 ms, not the wait.
    let times = sql(
        &mut index,
        "SELECT total_time FROM profiler
         WHERE node_type = 'future' AND function_name IN ('.<lambda(main, 0)>', '.<lambda(main, 1)>')
         ORDER BY function_name",
    );
    let first_ns = times.rows[0][0].as_i64().unwrap();
    let second_ns = times.rows[1][0].as_i64().unwrap();
    assert!(
        second_ns >= 100_000_000 && second_ns < first_ns,
        "{first_ns} vs {second_ns}"
    );
    // Every node adds up.
    let unbalanced = sql(
        &mut index,
        "SELECT count(*) FROM profiler
         WHERE invocation_count != return_count + error_count + future_cancel_count + missing_count
            OR error_count != panic_error_count + nonpanic_error_count
            OR (node_type = 'function' AND future_cancel_count != 0)
            OR (node_type = 'future' AND missing_count != 0)",
    );
    assert_eq!(unbalanced.rows, vec![vec![json!(0)]]);
}

/// COUNT over a value inside a capture counts the rows where it IS NOT NULL,
/// and COUNT(DISTINCT ...) counts distinct values. COUNT(column) still counts
/// captured values without reading them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn count_over_a_value_skips_missing_keys() {
    let project = tempfile::tempdir().unwrap();
    record(project.path(), &[(1, "ann"), (7, "bob"), (1, "ann")]).await;
    let mut index = index(project.path());
    let counts = sql(
        &mut index,
        "SELECT COUNT(*), COUNT(input_args['customer']['name']), COUNT(input_args['missing']),
           COUNT((input_args['missing'])), COUNT(DISTINCT input_args['customer']['name'])
         FROM spans WHERE span_name = 'user.Extract'",
    );
    assert_eq!(
        counts.rows,
        vec![vec![json!(3), json!(3), json!(0), json!(0), json!(2)]]
    );
    // The same rows as IS NOT NULL.
    let not_null = sql(
        &mut index,
        "SELECT COUNT(*) FROM spans
         WHERE span_name = 'user.Extract' AND input_args['missing'] IS NOT NULL",
    );
    assert_eq!(not_null.rows, vec![vec![json!(0)]]);
}

const GENERICS: &str = r#"
class Resume {
    name: string
}
class Box<T> {
    value: T
    function map<U>(self, f: (T) -> U throws never) -> Box<U> {
        Box<U> { value: f(self.value) }
    }
}
interface Holder<T> {
    function get(self) -> T throws never
    function get_or<D>(self, fallback: D) -> T throws never {
        self.get()
    }
}
class IntHolder {
    value: int
    implements Holder<int> {
        function get(self) -> int { self.value }
    }
}
function Pick<T>(x: T) -> T { x }
function Plain(n: int) -> int { n }
function Wrap<T>(x: T) -> int {
    let f = (y: int) -> int { y + 1 };
    f(1)
}
function Through<H extends Holder<int>>(h: H) -> int { h.get_or("x") }
function main(n: int) -> int {
    let a = Pick(n);
    let r = Pick(Resume { name: "ann" });
    let rs = Pick([r]);
    let b = Box<int> { value: n }.map((v: int) -> string { "s" });
    let h = IntHolder { value: 3 };
    let c = h.get_or(true);
    let d = Through(h);
    let w = Wrap("x");
    let child = spawn { Plain(n) };
    a + Plain(n) + c + d + w + (await child)
}
"#;

/// `value` without the definitions its classes and enums carry
/// (`type_definitions.rs` covers those).
fn without_definitions(value: &Json) -> Json {
    match value {
        Json::Object(map) => Json::Object(
            map.iter()
                .filter(|(key, _)| {
                    !matches!(
                        key.as_str(),
                        "def_id" | "definition" | "$def_id" | "$definition"
                    )
                })
                .map(|(key, item)| (key.clone(), without_definitions(item)))
                .collect(),
        ),
        Json::Array(items) => Json::Array(items.iter().map(without_definitions).collect()),
        other => other.clone(),
    }
}

/// Each generic call's span records its type arguments by type-parameter
/// name, as each kind of frame holds them. Non-generic calls and futures
/// record none, and a query that doesn't read the column loads no blob.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generic_calls_record_their_type_args_by_name() {
    let project = tempfile::tempdir().unwrap();
    let results = record_program(
        project.path(),
        GENERICS,
        &[
            "Pick",
            "Plain",
            "map",
            "get_or",
            "Through",
            "Wrap",
            "<lambda(Wrap, 0)>",
        ],
        &[("main", 2)],
    )
    .await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    let mut index = index(project.path());
    let ty = |name: &str| json!({ "$type": { "type": name } });
    let class =
        |name: &str| json!({ "$type": { "type": "class", "name": format!("user.{name}") } });
    let resumes = json!({ "$type": {
        "type": "list",
        "item": { "type": "class", "name": "user.Resume" },
    } });
    let expected = vec![
        // A lambda's frame is its enclosing function's.
        vec![
            json!(".<lambda(Wrap, 0)>"),
            json!({"T": ty("string")}),
            ty("string"),
        ],
        // A method of a generic class: the class's parameter, then its own.
        vec![
            json!("user.Box.map"),
            json!({"T": ty("int"), "U": ty("string")}),
            ty("int"),
        ],
        // An interface's default method adopted by IntHolder: its Self, the
        // interface's parameter, then its own. Called directly, then through
        // virtual dispatch on Through's H.
        vec![
            json!("user.Holder.get_or"),
            json!({"Self": class("IntHolder"), "T": ty("int"), "D": ty("bool")}),
            ty("int"),
        ],
        vec![
            json!("user.Holder.get_or"),
            json!({"Self": class("IntHolder"), "T": ty("int"), "D": ty("string")}),
            ty("int"),
        ],
        vec![json!("user.Pick"), json!({"T": ty("int")}), ty("int")],
        vec![
            json!("user.Pick"),
            json!({"T": class("Resume")}),
            class("Resume"),
        ],
        vec![json!("user.Pick"), json!({"T": resumes}), resumes],
        vec![json!("user.Plain"), Json::Null, Json::Null],
        vec![json!("user.Plain"), Json::Null, Json::Null],
        vec![
            json!("user.Through"),
            json!({"H": class("IntHolder")}),
            Json::Null,
        ],
        vec![json!("user.Wrap"), json!({"T": ty("string")}), ty("string")],
    ];
    for relation in ["spans", "span_announcements"] {
        let calls = sql(
            &mut index,
            &format!(
                "SELECT span_name, type_args, type_args['T'] FROM {relation}
                 WHERE span_type = 'function' ORDER BY span_name, start_time"
            ),
        );
        let rows: Vec<Vec<Json>> = calls
            .rows
            .iter()
            .map(|row| row.iter().map(without_definitions).collect())
            .collect();
        assert_eq!(rows, expected, "{relation}");
        // A class argument names its definition.
        assert!(
            calls.rows[5][1]["T"]["$type"]["def_id"].is_string(),
            "{relation}"
        );
        assert_eq!(calls.columns[1].column_type, "baml_value");
        let futures = sql(
            &mut index,
            &format!(
                "SELECT COUNT(*), COUNT(type_args) FROM {relation}
                 WHERE span_type = 'future' AND span_name != 'baml.gc'"
            ),
        );
        assert_eq!(futures.rows, vec![vec![json!(2), json!(0)]], "{relation}");
    }

    let loads = |index: &mut baml_query_btel::Index, text: &str| {
        sql(index, text).outcome.query.values.cas_loads
    };
    assert_eq!(
        loads(
            &mut index,
            "SELECT span_name, COUNT(type_args) FROM spans GROUP BY span_name"
        ),
        0
    );
    let inputs = loads(&mut index, "SELECT input_args FROM spans");
    let types = loads(&mut index, "SELECT type_args FROM spans");
    assert!(types > 0);
    // The columns share only the definition groups both name: Resume's and
    // IntHolder's, loaded once.
    assert_eq!(
        loads(&mut index, "SELECT input_args, type_args FROM spans"),
        inputs + types - 2,
        "reading the inputs loads none of the type arguments' own blobs"
    );
}

/// `ai.Agent.run<Out>`, which runs an LLM function's call, names its frame's
/// one slot, so its span would record the output type the call asked for.
#[test]
fn the_agent_runner_names_its_output_type() {
    let program = baml_test_support::compile_source(GENERICS);
    let names: Vec<&[String]> = program
        .objects
        .0
        .iter()
        .filter_map(|object| match object {
            // The body `ai.Agent` provides for `ai.Runner.run`.
            bex_vm_types::Object::Function(f)
                if matches!(
                    &f.identity,
                    bex_vm_types::types::FunctionIdentity::InterfaceBody(
                        bex_vm_types::types::BodyKey::ImplMethod(body),
                    ) if body.method.as_str() == "run"
                        && body.interface.path.name.as_str() == "Runner"
                ) =>
            {
                Some(f.type_param_names.as_slice())
            }
            _ => None,
        })
        .collect();
    assert_eq!(names, [["Out"]]);
}

// The contract is the persisted evidence: BAML assertions cannot see BTEL
// parent IDs, snapshot timing, outcome tags, or population aggregates.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_span_lifetime_values_and_population() {
    let project = tempfile::tempdir().unwrap();
    let source = r#"
        function Associated(value: int) -> int { value + 100 }
        function Child() -> int { 9 }
        function main(n: int) -> int {
            let input: map<string, unknown> = { "value": n };
            let span = trace.start_span(Associated, inputs = input, metadata = { "owner": "stream" });
            input["value"] = 99;
            span.run(() -> { log.info("manual child"); Child($trace = trace.span()); });
            span.finish(42);
            span.fail("ignored");
            span.close();
            let closed = trace.start_span("abandoned");
            closed.close();
            let failure = trace.start_span("failed");
            failure.fail("broken");
            let dropped = trace.start_span("dropped");
            0
        }
    "#;
    assert_eq!(
        record_program(project.path(), source, &[], &[("main", 7)]).await,
        vec![Ok(bex_engine::BexExternalValue::Int(0))]
    );
    let mut index = index(project.path());
    let result = sql(
        &mut index,
        "SELECT span_name, status, input_args['value'], output_value FROM spans
         WHERE span_type = 'function' AND span_name IN ('abandoned', 'dropped', 'failed', 'user.Associated') ORDER BY span_name",
    );
    assert_eq!(
        result.rows,
        vec![
            vec![json!("abandoned"), json!("closed"), Json::Null, Json::Null],
            vec![json!("dropped"), json!("closed"), Json::Null, Json::Null],
            vec![json!("failed"), json!("user_error"), Json::Null, Json::Null],
            vec![
                json!("user.Associated"),
                json!("return"),
                json!(7),
                json!(42)
            ],
        ]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT SUM(invocation_count) FROM profiler WHERE function_name = 'user.Associated'"
        )
        .rows,
        vec![vec![json!(1)]]
    );
    let ancestry = sql(
        &mut index,
        "WITH RECURSIVE ancestors(child_id, ancestor_id) AS (
           SELECT span_id, parent_span_id FROM spans
           UNION ALL
           SELECT a.child_id, s.parent_span_id FROM ancestors a
           JOIN spans s ON s.span_id = a.ancestor_id
         )
         SELECT count(*) FROM spans child
         JOIN ancestors a ON a.child_id = child.span_id
         JOIN spans owner ON owner.span_id = a.ancestor_id
         WHERE child.span_name = 'user.Child' AND child.span_type = 'function'
           AND owner.span_type = 'function' AND owner.span_name = 'user.Associated'",
    );
    assert_eq!(ancestry.rows, vec![vec![json!(1)]]);
    assert_eq!(
        sql(
            &mut index,
            "SELECT count(*) FROM spans WHERE span_type = 'future' AND span_name != 'baml.gc'"
        )
        .rows,
        vec![vec![json!(1)]],
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_span_can_resume_in_another_root_call_and_close_during_gc() {
    use std::sync::Arc;

    use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder, TelemetryRecording};
    use sys_native::SysOpsExt;

    let project = tempfile::tempdir().unwrap();
    let program = baml_test_support::compile_source(
        r#"
        function open(n: int) -> trace.Span {
            trace.start_span("retained", inputs = { "n": n }, metadata = { "phase": "owner" })
        }
        function child() -> int { 77 }
        function resume(span: trace.Span) -> int {
            let initial_metadata = trace.current_context().metadata;
            for (let key in initial_metadata.keys()) {
                assert.is_true(key.starts_with("baml.ctx."));
            }
            assert.is_true(initial_metadata.has("baml.ctx.baml_version"));
            assert.is_true(initial_metadata.has("baml.ctx.os"));
            assert.is_true(initial_metadata.has("baml.ctx.architecture"));
            assert.is_true(initial_metadata.has("baml.ctx.is_ci"));
            let value = span.run(() -> {
                assert.equal(trace.current_context().metadata["phase"], "owner");
                baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
                child($trace = trace.span())
            });
            span.run(() -> { throw "expected"; }) catch_all (e) { _ => {} };
            assert.equal(trace.current_context().metadata, initial_metadata);
            span.finish(value);
            value
        }
        function after_gc() -> int { 1 }
    "#,
    );
    let engine = Arc::new(
        BexEngine::new_with_telemetry_recording(
            program,
            Arc::new(sys_native::SysOps::native()),
            vec![],
            None,
            btel_clock::ClockMode::Monotonic,
            TelemetryRecording::local_files(project.path(), RecordingConfig::default()),
        )
        .unwrap(),
    );
    let context = || FunctionCallContextBuilder::new(sys_types::CallId::next()).build();
    let span = engine
        .call_function("open", vec![BexExternalValue::Int(1)], context(), false)
        .await
        .unwrap();
    // Holding the span between root calls extends its lifetime, not its await time.
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        engine
            .call_function("resume", vec![span], context(), true)
            .await
            .unwrap(),
        BexExternalValue::Int(77)
    );
    let dropped = engine
        .call_function("open", vec![BexExternalValue::Int(2)], context(), false)
        .await
        .unwrap();
    drop(dropped);
    engine.collect_garbage().await;
    engine.collect_garbage().await;
    engine
        .call_function("after_gc", vec![], context(), true)
        .await
        .unwrap();
    engine.record_process_exit(ProcessStatus::Success);
    tokio::time::timeout(Duration::from_secs(10), engine.shutdown())
        .await
        .unwrap();
    assert_eq!(engine.telemetry_result(), Some(Ok(())));
    let mut index = index(project.path());
    let result = sql(
        &mut index,
        "SELECT input_args['n'], status, output_value FROM spans
        WHERE span_type = 'function' AND span_name = 'retained' ORDER BY start_time",
    );
    assert_eq!(
        result.rows,
        vec![
            vec![json!(1), json!("return"), json!(77)],
            vec![json!(2), json!("closed"), Json::Null],
        ]
    );
    let (waited, lifetime): (i64, i64) = index
        .connection()
        .query_row(
            "SELECT c.self_await_ticks, c.exited_ticks - c.entered_ticks
         FROM call c JOIN call_path p USING (rec, call_path_id)
         JOIN function_def f ON f.rec = c.rec AND f.function_id = p.callee_function_id
         WHERE f.fqn = 'retained' AND c.outcome = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(
        waited > 0,
        "the wait in a later root is charged to its owned span"
    );
    assert!(
        waited < lifetime,
        "holding an inactive span is not counted as await time"
    );
    // The resumed child uses the new root's execution and clock, while its
    // manual parent remains associated with the original root.
    assert_eq!(
        sql(
            &mut index,
            "WITH RECURSIVE ancestry(child, ancestor) AS (
                SELECT span_id, parent_span_id FROM spans
                UNION ALL
                SELECT a.child, s.parent_span_id FROM ancestry a
                  JOIN spans s ON s.span_id = a.ancestor
                WHERE s.parent_span_id IS NOT NULL
             )
             SELECT child.future_id = resumed.span_id, owner.future_id != child.future_id,
                child.start_time >= resumed.start_time, child.end_time <= resumed.end_time
         FROM spans child JOIN ancestry a ON a.child = child.span_id
         JOIN spans owner ON a.ancestor = owner.span_id AND owner.span_type = 'function' AND owner.span_name = 'retained'
         JOIN spans resumed ON resumed.span_name = 'user.resume' AND resumed.span_type = 'future'
         WHERE child.span_name = 'user.child' AND child.span_type = 'function'"
        )
        .rows,
        vec![vec![json!(1), json!(1), json!(1), json!(1)]]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT count(*) FROM spans WHERE span_type = 'future' AND span_name != 'baml.gc'"
        )
        .rows,
        vec![vec![json!(4)]]
    );
    let collected_before_shutdown = sql(
        &mut index,
        "SELECT owner.end_time <= marker.start_time FROM spans owner JOIN spans marker
         ON marker.span_name = 'user.after_gc' AND marker.span_type = 'future'
         WHERE owner.span_type = 'function' AND owner.span_name = 'retained' AND owner.input_args['n'] = 2",
    );
    assert_eq!(collected_before_shutdown.rows, vec![vec![json!(1)]]);
    assert!(!result.outcome.unsealed);
    assert!(
        result.outcome.diagnostics.is_empty(),
        "{:?}",
        result.outcome.diagnostics
    );
}

// BAML cannot inspect persisted parent/future IDs or profiler attribution.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_scopes_preserve_execution_spawn_and_unwind_ancestry() {
    let project = tempfile::tempdir().unwrap();
    let source = r#"
        function Leaf() -> int { 1 }
        function Boom() -> int { throw "expected"; }
        function main(n: int) -> int {
            let initial_metadata = trace.current_context().metadata;
            for (let key in initial_metadata.keys()) {
                assert.is_true(key.starts_with("baml.ctx."));
            }
            assert.is_true(initial_metadata.has("baml.ctx.baml_version"));
            assert.is_true(initial_metadata.has("baml.ctx.os"));
            assert.is_true(initial_metadata.has("baml.ctx.architecture"));
            assert.is_true(initial_metadata.has("baml.ctx.is_ci"));
            let outer = trace.start_span("outer", metadata = { "scope": "outer" });
            let inner = trace.start_span("inner", parent = outer, metadata = { "scope": "inner" });
            outer.run(() -> {
                inner.run(() -> {
                    assert.equal(trace.current_context().metadata["scope"], "inner");
                    Boom($trace = trace.span());
                }) catch_all (e) { _ => {} };
                assert.equal(trace.current_context().metadata["scope"], "outer");
                Leaf($trace = trace.span());
                let task = spawn {
                    assert.equal(trace.current_context().metadata["scope"], "outer");
                    inner.run(() -> {
                        assert.equal(trace.current_context().metadata["scope"], "inner");
                        Leaf($trace = trace.span())
                    });
                    assert.equal(trace.current_context().metadata["scope"], "outer");
                    Leaf($trace = trace.span())
                };
                assert.equal(await task, 1);
                assert.equal(trace.current_context().metadata["scope"], "outer");
            });
            assert.equal(trace.current_context().metadata, initial_metadata);
            inner.close();
            outer.close();
            Leaf($trace = trace.span())
        }
    "#;
    assert_eq!(
        record_program(project.path(), source, &[], &[("main", 0)]).await,
        vec![Ok(bex_engine::BexExternalValue::Int(1))]
    );
    let mut index = index(project.path());
    // High telemetry retains real lambda/function frames between the leaf and
    // its owned operation. Follow identities to the nearest owner, including
    // the future of work spawned inside that owner, instead of requiring an
    // immediate parent or a shared execution thread.
    let ancestry = "WITH RECURSIVE owner_of(child, ancestor) AS (
        SELECT span_id, parent_span_id FROM spans
        UNION ALL
        SELECT a.child, s.parent_span_id FROM owner_of a
          JOIN spans s ON s.span_id = a.ancestor
        WHERE s.parent_span_id IS NOT NULL AND
          (s.span_type != 'function' OR s.span_name NOT IN ('inner', 'outer'))
    )";
    let result = sql(
        &mut index,
        &format!(
            "{ancestry}
         SELECT parent.span_name, child.future_id = parent.future_id, count(*)
         FROM spans child JOIN owner_of a ON a.child = child.span_id
         JOIN spans parent ON a.ancestor = parent.span_id
         WHERE child.span_name = 'user.Leaf' AND child.span_type = 'function'
           AND parent.span_type = 'function' AND parent.span_name IN ('inner', 'outer')
         GROUP BY parent.span_name, child.future_id = parent.future_id
         ORDER BY parent.span_name, child.future_id = parent.future_id"
        ),
    );
    assert_eq!(
        result.rows,
        vec![
            vec![json!("inner"), json!(0), json!(1)],
            vec![json!("outer"), json!(0), json!(1)],
            vec![json!("outer"), json!(1), json!(1)],
        ]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT count(*) FROM spans WHERE span_type = 'future' AND span_name != 'baml.gc'"
        )
        .rows,
        vec![vec![json!(2)]]
    );
    assert_eq!(
        sql(
            &mut index,
            &format!(
                "{ancestry}
         SELECT parent.span_name, child.status FROM spans child
         JOIN owner_of a ON a.child = child.span_id
         JOIN spans parent ON a.ancestor = parent.span_id
         WHERE child.span_name = 'user.Boom' AND child.span_type = 'function'
           AND parent.span_type = 'function' AND parent.span_name IN ('inner', 'outer')"
            )
        )
        .rows,
        vec![vec![json!("inner"), json!("user_error")]]
    );
    assert_eq!(sql(&mut index,
        "SELECT sum(invocation_count), sum(return_count) FROM profiler WHERE function_name = 'user.Leaf'"
    ).rows, vec![vec![json!(4), json!(4)]]);
    assert!(!result.outcome.unsealed);
    assert!(result.outcome.diagnostics.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owned_operation_rows_match_across_execution_paths() {
    let project = tempfile::tempdir().unwrap();
    assert_eq!(
        record_program(
            project.path(),
            include_str!("support/owned_spans.baml"),
            &[],
            &[("main", 0)]
        )
        .await,
        vec![Ok(bex_engine::BexExternalValue::Int(42))]
    );
    let mut index = index(project.path());
    let rows = sql(
        &mut index,
        "SELECT input_args, output_value, error_value, span_reason FROM spans
         WHERE span_type = 'function' AND span_name = 'user.Extract' AND status = 'return' ORDER BY start_time",
    );
    assert_eq!(
        rows.rows.len(),
        5,
        "one row each for direct, pointer, Agent, call, and stream"
    );
    for row in &rows.rows {
        assert_eq!(row, &rows.rows[0]);
        assert_eq!(row[0]["input"], json!("shared"));
        assert_eq!(row[1]["value"], json!(42));
        assert_eq!(row[2], Json::Null);
        assert_eq!(row[3], json!("other"));
    }
    assert_eq!(sql(&mut index,
        "SELECT context_metadata['hook'], context_metadata['hook_only'], context_metadata['caller']
         FROM spans WHERE span_type = 'function' AND span_name = 'user.Extract' AND status = 'return' ORDER BY start_time").rows,
        vec![
            vec![json!("reserved"), json!("yes"), json!("held")],
            vec![json!("hook"), json!("yes"), Json::Null],
            vec![Json::Null, Json::Null, Json::Null],
            vec![Json::Null, Json::Null, Json::Null],
            vec![Json::Null, Json::Null, Json::Null],
        ]);
    let errors = sql(
        &mut index,
        "SELECT error_value FROM spans WHERE span_type = 'function' AND span_name = 'user.Extract' AND status = 'user_error'",
    );
    assert_eq!(errors.rows.len(), 1);
    assert_eq!(errors.rows[0][0]["$class"], json!("baml.errors.Context"));
    assert_eq!(
        errors.rows[0][0]["error"]["$class"],
        json!("ai.errors.ParseFailed")
    );
    assert!(
        errors.rows[0][0]["stack_trace"]["frames"]
            .as_array()
            .is_some_and(|frames| !frames.is_empty())
    );
    assert_eq!(sql(&mut index,
        "SELECT count(*) FROM spans WHERE span_type = 'function' AND span_name = 'user.Extract' AND status = 'closed' AND output_value IS NULL AND error_value IS NULL").rows,
        vec![vec![json!(1)]]);
    assert_eq!(sql(&mut index,
        "SELECT count(*) FROM spans WHERE span_type = 'function' AND span_name IN ('user.Extract@spec', 'user.Extract@stream', 'ai.Agent.run', 'ai.FunctionSpec.call', 'ai.stream.from_spec')").rows,
        vec![vec![json!(0)]]);
    assert_eq!(
        sql(
            &mut index,
            "SELECT sum(invocation_count) FROM profiler WHERE function_name = 'user.Extract'"
        )
        .rows,
        vec![vec![json!(6)]]
    );
    assert!(!rows.outcome.unsealed);
    assert!(rows.outcome.diagnostics.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_spec_executions_keep_separate_claims_and_bind_defaults_once() {
    let project = tempfile::tempdir().unwrap();
    let source = format!(
        "{}\n{}",
        include_str!("support/owned_spans.baml"),
        r#"
        class Bindings { defaults: int, }
        function bind_input(counts: Bindings) -> string {
            counts.defaults += 1;
            "bound once"
        }
        function Defaulted(counts: Bindings, input: string = bind_input(counts)) -> Answer {
            client: "openai/gpt-4o-mini"
            prompt: `Extract ${input}. ${ctx.output_format()}`
        }
        function overlap(event: ai.events.Event) -> void {
            match (event) {
                ai.events.RunStarted => {
                    baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
                },
                _ => {},
            }
        }
        function concurrent(n: int) -> int {
            let counts = Bindings { defaults: 0 };
            let spec = Defaulted@spec(counts);
            assert.equal(counts.defaults, 1);
            let first = trace.span(inputs = true).context(metadata = { "execution": "first" }).reserve();
            let second = trace.span(inputs = true).context(metadata = { "execution": "second" }).reserve();
            assert.equal(first.id() == second.id(), false);
            let a = spawn {
                spec.call(client = Scripted { chunks: ["{\"value\":42}"] }, on_event = overlap, $trace = first)
            };
            let b = spawn {
                ai.Agent.new(client = Scripted { chunks: ["{\"value\":43}"] }, on_event = overlap)
                    .run(spec, $trace = second).value
            };
            assert.equal((await a).value, 42);
            assert.equal((await b).value, 43);
            assert.equal(counts.defaults, 1);
            assert.equal(spec.arguments().has("client"), false);
            assert.equal(spec.arguments().has("on_event"), false);
            0
        }
        "#,
    );
    assert_eq!(
        record_program(project.path(), &source, &[], &[("concurrent", 0)]).await,
        vec![Ok(bex_engine::BexExternalValue::Int(0))]
    );
    let mut index = index(project.path());
    let result = sql(
        &mut index,
        "SELECT context_metadata['execution'], input_args['input'],
                input_args['counts']['defaults'], output_value['value'], status
         FROM spans WHERE span_type = 'function' AND span_name = 'user.Defaulted'
         ORDER BY output_value['value']",
    );
    assert_eq!(
        result.rows,
        vec![
            vec![
                json!("first"),
                json!("bound once"),
                json!(1),
                json!(42),
                json!("return")
            ],
            vec![
                json!("second"),
                json!("bound once"),
                json!(1),
                json!(43),
                json!("return")
            ],
        ]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT a.span_id != b.span_id, a.future_id != b.future_id,
                    a.start_time < b.end_time AND b.start_time < a.end_time
             FROM spans a JOIN spans b
             WHERE a.span_type = 'function' AND a.span_name = 'user.Defaulted' AND b.span_type = 'function' AND b.span_name = 'user.Defaulted'
               AND a.output_value['value'] = 42 AND b.output_value['value'] = 43"
        )
        .rows,
        vec![vec![json!(1), json!(1), json!(1)]]
    );
    assert!(!result.outcome.unsealed);
    assert!(result.outcome.diagnostics.is_empty());
}

/// BAMLGH-112: with no `$trace` hook and the default telemetry level, an LLM
/// function whose client is an expression still owns a span named after it,
/// and as an entry point it names its root future.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expression_client_llm_function_owns_its_span_and_names_its_entry_future() {
    let project = tempfile::tempdir().unwrap();
    let source = format!(
        "{}\n{}",
        include_str!("support/owned_spans.baml"),
        r#"
        function scripted() -> ai.Client {
            Scripted { chunks: ["{\"value\":42}"] }
        }
        function Plain(n: int) -> Answer {
            client: scripted()
            prompt: `Extract ${n}. ${ctx.output_format()}`
        }
        function nested(n: int) -> int {
            Plain(n).value
        }
        "#
    );
    let int = |n| bex_engine::BexCallArg::Provided(Box::new(bex_engine::BexExternalValue::Int(n)));
    let omitted = || bex_engine::BexCallArg::OmittedDefault;
    let results = record_program_calls(
        project.path(),
        &source,
        &[],
        vec![
            // `client` and `on_event` are the compiler-injected overrides.
            ("Plain", vec![int(1), omitted(), omitted()]),
            ("nested", vec![int(2)]),
        ],
        RecordingConfig::default(),
    )
    .await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    let mut index = index(project.path());
    assert_eq!(
        sql(
            &mut index,
            "SELECT span_name FROM spans WHERE span_type = 'future' AND parent_span_id IS NULL
             AND span_name != 'baml.gc' ORDER BY start_time"
        )
        .rows,
        vec![vec![json!("user.Plain")], vec![json!("user.nested")]]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT parent.span_type, parent.span_name FROM spans child
             JOIN spans parent ON parent.span_id = child.parent_span_id
             WHERE child.span_type = 'function' AND child.span_name = 'user.Plain'
             ORDER BY child.start_time"
        )
        .rows,
        vec![
            vec![json!("future"), json!("user.Plain")],
            vec![json!("future"), json!("user.nested")],
        ]
    );
    assert_eq!(
        sql(
            &mut index,
            "SELECT parent.span_name FROM spans child
             JOIN spans parent ON parent.span_id = child.parent_span_id
             WHERE child.span_name LIKE '%.invoke' ORDER BY child.start_time"
        )
        .rows,
        vec![vec![json!("user.Plain")], vec![json!("user.Plain")]]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owned_spans_preserve_callable_type_arguments_and_exact_input_maps() {
    let project = tempfile::tempdir().unwrap();
    let source = r#"
        function Target<T>(value: T) -> T { value }
        class Holder<T> {
            item: T,
            function target<U>(self, value: U) -> U { value }
        }
        function closure<T>(value: T) -> () -> T throws never { () -> { value } }
        function main(n: int) -> int {
            let generic = trace.start_span(Target<int>, inputs = { "misspelled": n, "extra": true });
            generic.finish(7);
            let holder = Holder<int> { item: n };
            let method = trace.start_span(holder.target<string>, inputs = {});
            holder.item = n + 1;
            method.finish("done");
            let captured = trace.start_span(closure<string>("captured"), inputs = {});
            captured.finish("captured");
            0
        }
    "#;
    assert_eq!(
        record_program(project.path(), source, &[], &[("main", 3)]).await,
        vec![Ok(bex_engine::BexExternalValue::Int(0))]
    );
    let mut index = index(project.path());
    let result = sql(
        &mut index,
        "SELECT span_name, type_args, input_args FROM spans
        WHERE span_type = 'function' AND output_value IS NOT NULL ORDER BY span_name",
    );
    let int = json!({"$type": {"type": "int"}});
    let string = json!({"$type": {"type": "string"}});
    assert_eq!(
        result.rows,
        vec![
            vec![
                json!(".<lambda(closure, 0)>"),
                json!({"T": string}),
                json!({})
            ],
            vec![
                json!("user.Holder.target"),
                json!({"T": int, "U": string}),
                json!({})
            ],
            vec![
                json!("user.Target"),
                json!({"T": int}),
                json!({"misspelled": 3, "extra": true})
            ],
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generic_and_method_operations_preserve_bindings_across_execution_paths() {
    let project = tempfile::tempdir().unwrap();
    let source = format!(
        "{}\n{}",
        include_str!("support/owned_spans.baml"),
        r#"
        function Generic<T>(input: string) -> T {
            client: "openai/gpt-4o-mini"
            prompt: `Extract ${input}. ${ctx.output_format()}`
        }
        class Extractor<T> {
            label: T,
            function Extract<U>(self, input: string) -> U {
                client: "openai/gpt-4o-mini"
                prompt: `Extract ${input} for ${self.label}. ${ctx.output_format()}`
            }
        }
        function bindings(n: int) -> int {
            let provider = Scripted { chunks: ["{\"value\":42}"] };
            Generic<Answer>("shared", client = provider);
            let generic = Generic<Answer>;
            generic("shared", client = provider);
            ai.Agent.new(client = provider).run(Generic@spec<Answer>("shared"));
            Generic@spec<Answer>("shared").call(client = provider);
            Generic@stream<Answer>("shared", client = provider).final();

            let extractor = Extractor<string> { label: "target" };
            extractor.Extract<Answer>("shared", client = provider);
            let method = extractor.Extract<Answer>;
            method("shared", client = provider);
            ai.Agent.new(client = provider).run(extractor.Extract@spec<Answer>("shared"));
            extractor.Extract@spec<Answer>("shared").call(client = provider);
            extractor.Extract@stream<Answer>("shared", client = provider).final();
            0
        }
    "#
    );
    assert_eq!(
        record_program(project.path(), &source, &[], &[("bindings", 0)]).await,
        vec![Ok(bex_engine::BexExternalValue::Int(0))]
    );
    let mut index = index(project.path());
    for target in ["user.Generic", "user.Extractor.Extract"] {
        let result = sql(
            &mut index,
            &format!(
                "SELECT type_args, input_args, output_value, status
            FROM spans WHERE span_type = 'function' AND span_name = '{target}' ORDER BY start_time"
            ),
        );
        assert_eq!(
            result.rows.len(),
            5,
            "{target}: direct, pointer, Agent, call, stream"
        );
        for row in &result.rows {
            assert_eq!(
                row, &result.rows[0],
                "{target}: bindings and values agree across paths"
            );
            assert_eq!(row[2]["value"], json!(42));
            assert_eq!(row[3], json!("return"));
        }
        if target == "user.Generic" {
            assert_eq!(
                without_definitions(&result.rows[0][0]),
                json!({"T": {"$type": {"type": "class", "name": "user.Answer"}}})
            );
        } else {
            assert_eq!(
                without_definitions(&result.rows[0][0]),
                json!({
                    "T": {"$type": {"type": "string"}},
                    "U": {"$type": {"type": "class", "name": "user.Answer"}},
                })
            );
        }
        assert!(result.outcome.diagnostics.is_empty());
    }
}

/// A `for` over an array runs the array's hidden `iter`, which the linker
/// copies into the function holding the loop, and the iterator's hidden
/// `next`. Neither has a span, and that function keeps the one its caller gave
/// it: a hook copied along would act on its frame and hide it. `work` declares
/// no hook of its own, since nothing is copied into a function that does.
#[tokio::test]
async fn a_for_loop_leaves_its_functions_span_alone() {
    use bex_vm_types::bytecode::Instruction;

    let source = r#"
        /// baml:$trace=trace.span
        function step(item: int) -> int { item * 2 }
        function work(n: int) -> int {
            let sum = 0;
            for (let item in [n, n + 1, n + 2]) { sum += step(item); }
            sum
        }
        function main(n: int) -> int { work(n, $trace = trace.span()) }
    "#;
    let program = baml_test_support::compile_linked(source, baml_test_support::OptLevel::Two);
    let work = program.rendered_callables()["user.work"].object;
    let Some(bex_vm_types::Object::Function(work)) = program.objects.get(work.raw()) else {
        panic!("expected a function");
    };
    let calls: Vec<&Instruction> = work
        .bytecode
        .instructions
        .iter()
        .filter(|instruction| {
            matches!(
                instruction,
                Instruction::Call { .. }
                    | Instruction::CallHooked { .. }
                    | Instruction::CallIndirect
                    | Instruction::CallLocal { .. }
                    | Instruction::VirtualCall { .. }
            )
        })
        .collect();
    assert!(
        matches!(calls.as_slice(), [Instruction::CallHooked { .. }]),
        "`iter` and `next` are copied into `work`, whose only call is to `step`: {:?}",
        work.bytecode.instructions
    );
    let project = tempfile::tempdir().unwrap();
    let n = bex_engine::BexExternalValue::Int(1);
    let results = record_compiled_calls(
        project.path(),
        program,
        &[],
        vec![("main", vec![bex_engine::BexCallArg::Provided(Box::new(n))])],
        RecordingConfig::default(),
    )
    .await;
    assert_eq!(results, vec![Ok(bex_engine::BexExternalValue::Int(12))]);
    let mut index = index(project.path());
    assert_eq!(
        sql(
            &mut index,
            "SELECT s.span_name, parent.span_name, count(*)
             FROM spans s LEFT JOIN spans parent ON parent.span_id = s.parent_span_id
             WHERE s.span_name != 'baml.gc' GROUP BY 1, 2 ORDER BY 1, 2"
        )
        .rows,
        vec![
            vec![json!("user.main"), json!(null), json!(1)],
            vec![json!("user.step"), json!("user.work"), json!(3)],
            vec![json!("user.work"), json!("user.main"), json!(1)],
        ]
    );
}
