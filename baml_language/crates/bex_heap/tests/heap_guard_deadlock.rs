use std::{sync::Arc, time::Duration};

use bex_heap::HeapPermitManager;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_park_must_not_block_new_permit() {
    let mgr = Arc::new(HeapPermitManager::new());

    let inactive_a = mgr.new_permit(()).await;
    let active_a = inactive_a.acquire().await;

    let mgr_b = Arc::clone(&mgr);
    let park = tokio::spawn(async move {
        let _guard = mgr_b.request_park().await;
    });

    tokio::time::sleep(Duration::from_millis(50)).await;

    let mgr_c = Arc::clone(&mgr);
    let new_permit_handle = tokio::spawn(async move {
        let _p = mgr_c.new_permit(()).await;
    });

    match tokio::time::timeout(Duration::from_secs(2), new_permit_handle).await {
        Ok(Ok(())) => {  }
        Ok(Err(join_err)) => panic!("new_permit task panicked: {join_err}"),
        Err(_) => panic!(
            "new_permit deadlocked waiting on the holders mutex while \
             request_park was holding it across acquire_many — see \
             baml_language/crates/bex_heap/src/heap_guard.rs request_park"
        ),
    }

    drop(active_a);
    park.await
        .expect("park task should complete after permit released");
}
