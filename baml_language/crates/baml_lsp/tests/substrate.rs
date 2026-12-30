//! The owner/snapshot substrate's two load-bearing properties, exercised
//! directly against `GlobalState` with a real thread pool.

use std::{
    path::PathBuf,
    sync::{Arc, Barrier, atomic::AtomicUsize},
    time::Duration,
};

use baml_base::SourceRootKind;
use baml_lsp::{
    LspError, OwnerEvent,
    executor::{Executors, ThreadPool, spawn_read},
    mutation::{RootSpec, SourceMutation},
    snapshot::RequestCx,
    state::GlobalState,
};

fn workspace(state: &mut GlobalState, root: &str, files: &[(&str, &str)]) {
    let applied = state.apply(vec![SourceMutation::UpsertRoot {
        spec: RootSpec {
            path: PathBuf::from(root),
            self_name: None,
            kind: SourceRootKind::Workspace,
            claim: baml_base::PackageClaim::default(),
            dependencies: Vec::new(),
        },
        files: files
            .iter()
            .map(|(name, text)| (PathBuf::from(root).join(name), (*text).to_owned()))
            .collect(),
    }]);
    assert!(applied.rejected.is_empty(), "{:?}", applied.rejected);
}

/// A read that reaches Salsa after the owner has started a mutation is
/// unwound with `PendingWrite` and reported as `ContentModified`; the
/// next read at the new revision succeeds.
#[test]
fn mid_read_mutation_yields_content_modified() {
    let mut state = GlobalState::new(Executors::single(Arc::new(ThreadPool::new(2))), None);
    workspace(&mut state, "/ws", &[("main.baml", "class A { x: int }\n")]);

    // Job entered its query → barrier 1; owner starts `set_*` (blocks until
    // the job's snapshot drops); helper releases barrier 2 → the job's next
    // query entry unwinds.
    let entered = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    let handle = state.handle();
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let entered = Arc::clone(&entered);
        let resume = Arc::clone(&resume);
        let snap = state.snapshot(RequestCx::default());
        spawn_read(
            state.request_executor(),
            snap,
            move |snap| {
                let files = baml_db::baml_compiler2_hir::compiler2_all_files(snap.db());
                entered.wait();
                resume.wait();
                // Any query entry after the owner's set_* has begun unwinds.
                for file in files {
                    let _ =
                        baml_db::baml_compiler2_hir::file_package::file_package(snap.db(), file);
                    let _ = baml_db::check::check_file(snap.db(), file);
                }
                Ok(serde_json::Value::Null)
            },
            move |outcome| {
                handle.post(OwnerEvent::RequestDone {
                    session: baml_lsp::SessionKey(1),
                    request_id: lsp_server::RequestId::from(1),
                    respond: Box::new(move |r| tx.send(r).unwrap()),
                    outcome,
                });
            },
        );
    }
    entered.wait();
    // Release the job just after the owner enters `apply` (set_* blocks the
    // owner until the job unwinds and drops its snapshot).
    let releaser = std::thread::spawn({
        let resume = Arc::clone(&resume);
        move || {
            std::thread::sleep(Duration::from_millis(50));
            resume.wait();
        }
    });
    let applied = state.apply(vec![SourceMutation::SetOverlay {
        path: PathBuf::from("/ws/main.baml"),
        text: "class A { x: int y: int }\n".to_owned(),
        version: Some(2),
    }]);
    releaser.join().unwrap();
    assert!(applied.rejected.is_empty());

    let event = state
        .events()
        .recv_timeout(Duration::from_secs(10))
        .expect("job reports back");
    let OwnerEvent::RequestDone {
        respond, outcome, ..
    } = event
    else {
        panic!("unexpected event");
    };
    let result: Result<serde_json::Value, LspError> = outcome
        .map_err(LspError::from)
        .and_then(std::convert::identity);
    respond(result);
    match rx.recv().unwrap() {
        Err(LspError::ContentModified(_)) => {}
        other => panic!("expected ContentModified, got {other:?}"),
    }

    // The state is intact: a fresh read at the new revision succeeds.
    let (tx2, rx2) = std::sync::mpsc::channel::<Result<usize, LspError>>();
    let snap = state.snapshot(RequestCx::default());
    spawn_read(
        state.request_executor(),
        snap,
        |snap| Ok(baml_db::baml_compiler2_hir::compiler2_all_files(snap.db()).len()),
        move |outcome| {
            tx2.send(
                outcome
                    .map_err(LspError::from)
                    .and_then(std::convert::identity),
            )
            .unwrap();
        },
    );
    let n = rx2.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
    assert!(n > 1, "stdlib + workspace file present");
}

/// A panicking read job is reported as `Internal`; the pool thread and the
/// owner state survive and serve the next request.
#[test]
fn injected_panic_is_internal_error_and_state_survives() {
    let mut state = GlobalState::new(Executors::single(Arc::new(ThreadPool::new(1))), None);
    workspace(&mut state, "/ws", &[("main.baml", "class A { x: int }\n")]);
    let (tx, rx) = std::sync::mpsc::channel::<Result<serde_json::Value, LspError>>();
    let counter = Arc::new(AtomicUsize::new(0));

    let snap = state.snapshot(RequestCx::default());
    spawn_read(
        state.request_executor(),
        snap,
        |_snap| -> Result<serde_json::Value, LspError> { panic!("injected") },
        {
            let tx = tx.clone();
            move |outcome| {
                tx.send(
                    outcome
                        .map_err(LspError::from)
                        .and_then(std::convert::identity),
                )
                .unwrap();
            }
        },
    );
    match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
        Err(LspError::Internal(message)) => assert!(message.contains("injected"), "{message}"),
        other => panic!("expected Internal, got {other:?}"),
    }

    // Same (single) pool thread, next job runs fine and the DB is usable.
    let snap = state.snapshot(RequestCx::default());
    let counter2 = Arc::clone(&counter);
    spawn_read(
        state.request_executor(),
        snap,
        move |snap| {
            counter2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serde_json::json!(
                baml_db::baml_compiler2_hir::compiler2_all_files(snap.db()).len()
            ))
        },
        move |outcome| {
            tx.send(
                outcome
                    .map_err(LspError::from)
                    .and_then(std::convert::identity),
            )
            .unwrap();
        },
    );
    let value = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
    assert!(value.as_u64().unwrap() > 1);
    assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 1);
    // And mutations still apply after the panic.
    let applied = state.apply(vec![SourceMutation::SetOverlay {
        path: PathBuf::from("/ws/main.baml"),
        text: "class B { y: int }\n".to_owned(),
        version: Some(3),
    }]);
    assert!(applied.rejected.is_empty());
}

/// A root that is upserted again takes the claim its manifest now makes: a
/// version bump, or a manifest discovered after the root was first created.
#[test]
fn a_reupserted_root_takes_the_current_claim() {
    let mut state = GlobalState::new(Executors::single(Arc::new(ThreadPool::new(1))), None);
    let upsert = |state: &mut GlobalState, claim: baml_base::PackageClaim| {
        let applied = state.apply(vec![SourceMutation::UpsertRoot {
            spec: RootSpec {
                path: PathBuf::from("/ws"),
                self_name: None,
                kind: SourceRootKind::Workspace,
                claim,
                dependencies: Vec::new(),
            },
            files: vec![(
                PathBuf::from("/ws/main.baml"),
                "class A { x: int }\n".to_owned(),
            )],
        }]);
        assert!(applied.rejected.is_empty(), "{:?}", applied.rejected);
    };
    let claimed = |state: &GlobalState| {
        let snap = state.snapshot(RequestCx::default());
        let db = snap.db();
        let root = db
            .source_root_for_path(&baml_db::canonicalize_lossy(std::path::Path::new("/ws")))
            .expect("the root exists");
        root.claim(db)
    };
    let version = |version: &str| baml_base::PackageClaim {
        identity: baml_base::ClaimedIdentity {
            name: Some("app".to_owned()),
            ..Default::default()
        },
        version: Some(version.to_owned()),
    };

    upsert(&mut state, baml_base::PackageClaim::default());
    assert_eq!(claimed(&state), baml_base::PackageClaim::default());
    upsert(&mut state, version("1.0.0"));
    assert_eq!(claimed(&state), version("1.0.0"));
    upsert(&mut state, version("2.0.0"));
    assert_eq!(claimed(&state), version("2.0.0"));
}

/// A package holds the files its directory shows, so a document opened through
/// a link in it is the file discovery found there, and not the link's target.
#[cfg(unix)]
#[test]
fn a_document_opened_through_a_link_is_the_package_s_file() {
    let temp = tempfile::tempdir().unwrap();
    let at = |path: &str| temp.path().join(path);
    std::fs::create_dir_all(at("ws/baml_src")).unwrap();
    std::fs::create_dir(at("outside")).unwrap();
    std::fs::write(at("outside/linked.baml"), "class A { x: int }\n").unwrap();
    std::os::unix::fs::symlink(at("outside"), at("ws/baml_src/out")).unwrap();

    let mut state = GlobalState::new(Executors::single(Arc::new(ThreadPool::new(1))), None);
    let root = at("ws");
    workspace(
        &mut state,
        root.to_str().unwrap(),
        &[("baml_src/out/linked.baml", "class A { x: int }\n")],
    );

    let uri = lsp_types::Url::from_file_path(at("ws/baml_src/out/linked.baml")).unwrap();
    let path = baml_lsp::paths::canonical_document_path(state.roots(), &uri).unwrap();
    let applied = state.apply(vec![SourceMutation::SetDisk {
        path: path.clone(),
        text: "class B { x: int }\n".to_owned(),
    }]);
    assert!(applied.rejected.is_empty(), "{:?}", applied.rejected);

    let snap = state.snapshot(RequestCx::default());
    let db = snap.db();
    let file = db.get_file(&path).expect("the package holds the document");
    assert_eq!(file.path(db).as_str(), "baml_src/out/linked.baml");
    assert_eq!(file.text(db), "class B { x: int }\n");
    assert_eq!(db.root_files(file.source_root(db)), vec![file]);
}
