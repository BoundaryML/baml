use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use baml_db::ProjectDatabase;

use crate::{
    error::LspError,
    position_codec::PositionEncoding,
    roots::RootsView,
    state::{OpenDocuments, SourceRevision, TokenBaseline},
};

#[derive(Debug, Clone)]
pub struct RequestCx {
    pub encoding: PositionEncoding,
    pub snippet_support: bool,
    pub token_baselines: Arc<std::collections::HashMap<PathBuf, TokenBaseline>>,
}

impl Default for RequestCx {
    fn default() -> Self {
        Self {
            encoding: PositionEncoding::UTF16,
            snippet_support: false,
            token_baselines: Arc::new(std::collections::HashMap::new()),
        }
    }
}

pub struct Snapshot {
    db: ProjectDatabase,
    revision: SourceRevision,
    roots: Arc<RootsView>,
    open_documents: Arc<OpenDocuments>,
    cx: RequestCx,
    live: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot")
            .field("revision", &self.revision)
            .field("cx", &self.cx)
            .finish_non_exhaustive()
    }
}

impl Snapshot {
    pub(crate) fn mint(
        db: &ProjectDatabase,
        revision: SourceRevision,
        roots: Arc<RootsView>,
        open_documents: Arc<OpenDocuments>,
        cx: RequestCx,
        live: Arc<AtomicUsize>,
    ) -> Self {
        live.fetch_add(1, Ordering::SeqCst);
        Self {
            db: db.clone(),
            revision,
            roots,
            open_documents,
            cx,
            live,
        }
    }

    pub fn db(&self) -> &ProjectDatabase {
        &self.db
    }

    pub fn revision(&self) -> SourceRevision {
        self.revision
    }

    pub fn roots(&self) -> &RootsView {
        &self.roots
    }

    pub fn open_documents(&self) -> &OpenDocuments {
        &self.open_documents
    }

    pub fn cx(&self) -> &RequestCx {
        &self.cx
    }

    pub fn cancellation_token(&self) -> salsa::CancellationToken {
        salsa::Database::cancellation_token(&self.db)
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug)]
pub enum TaskFailure {
    Cancelled(salsa::Cancelled),
    Panicked(String),
}

impl From<TaskFailure> for LspError {
    fn from(failure: TaskFailure) -> Self {
        match failure {
            TaskFailure::Cancelled(salsa::Cancelled::PendingWrite) => LspError::ContentModified(
                "sources changed while the request was computing".to_owned(),
            ),
            TaskFailure::Cancelled(salsa::Cancelled::Local) => {
                LspError::RequestCanceled("request canceled".to_owned())
            }
            TaskFailure::Cancelled(salsa::Cancelled::PropagatedPanic) => LspError::ContentModified(
                "sources changed while the request was computing".to_owned(),
            ),
            TaskFailure::Cancelled(other) => LspError::Internal(format!("cancelled: {other}")),
            TaskFailure::Panicked(message) => {
                tracing::error!(%message, "request handler panicked");
                LspError::Internal(format!("handler panicked: {message}"))
            }
        }
    }
}

pub fn run_guarded<T>(
    snap: &Snapshot,
    f: impl FnOnce(&Snapshot) -> Result<T, LspError>,
) -> Result<Result<T, LspError>, TaskFailure> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        salsa::Cancelled::catch(std::panic::AssertUnwindSafe(|| f(snap)))
    })) {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(cancelled)) => Err(TaskFailure::Cancelled(cancelled)),
        Err(payload) => Err(TaskFailure::Panicked(panic_message(payload.as_ref()))),
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_salsa_unwind_asks_the_client_to_retry() {
        assert!(matches!(
            LspError::from(TaskFailure::Cancelled(salsa::Cancelled::PendingWrite)),
            LspError::ContentModified(_)
        ));
        assert!(matches!(
            LspError::from(TaskFailure::Cancelled(salsa::Cancelled::PropagatedPanic)),
            LspError::ContentModified(_)
        ));
        assert!(matches!(
            LspError::from(TaskFailure::Cancelled(salsa::Cancelled::Local)),
            LspError::RequestCanceled(_)
        ));
        assert!(matches!(
            LspError::from(TaskFailure::Panicked("boom".to_owned())),
            LspError::Internal(_)
        ));
    }
}
