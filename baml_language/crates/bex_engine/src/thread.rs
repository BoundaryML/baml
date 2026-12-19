use std::sync::Arc;

use ::bex_heap::{Tlab, TlabHolder};
use ::bex_vm_types::{HeapPtr, RootHaver, RootVisitor, types::FutureId};
use bex_vm::BexVm;
use bex_vm_types::cancellation::{CancellationObserver, CancellationSource};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct TaskCancel {
    own: CancellationToken,
    linked: Arc<[CancellationSource]>,
    deadline: Option<crate::invocation::InvocationDeadline>,
}

impl TaskCancel {
    pub fn root(own: CancellationToken) -> Self {
        Self {
            own,
            linked: Arc::from([]),
            deadline: None,
        }
    }

    pub fn detached(linked: impl IntoIterator<Item = CancellationSource>) -> Self {
        Self {
            own: CancellationToken::new(),
            linked: linked.into_iter().collect(),
            deadline: None,
        }
    }

    #[must_use]
    pub fn child(&self, linked: impl IntoIterator<Item = CancellationSource>) -> Self {
        Self {
            own: self.own.child_token(),
            linked: self.linked.iter().cloned().chain(linked).collect(),
            deadline: self.deadline,
        }
    }

    pub fn own(&self) -> &CancellationToken {
        &self.own
    }

    pub fn sources(&self) -> impl Iterator<Item = CancellationSource> + '_ {
        std::iter::once(self.own.clone().into()).chain(self.linked.iter().cloned())
    }

    pub fn is_cancelled(&self) -> bool {
        self.sources().any(|source| source.is_cancelled())
            || self
                .deadline
                .is_some_and(crate::invocation::InvocationDeadline::is_expired)
    }

    pub(crate) fn with_deadline(
        mut self,
        deadline: Option<crate::invocation::InvocationDeadline>,
    ) -> Self {
        self.deadline = deadline;
        self
    }

    pub(crate) fn deadline(&self) -> Option<crate::invocation::InvocationDeadline> {
        self.deadline
    }

    pub async fn cancelled(&self) {
        let sources = async {
            if self.linked.is_empty() {
                self.own.cancelled().await;
            } else {
                futures::future::select_all(
                    self.sources()
                        .map(|source| Box::pin(async move { source.cancelled().await })),
                )
                .await;
            }
        };
        match self.deadline {
            Some(deadline) => {
                tokio::select! { () = sources => {}, () = deadline.elapsed() => {} }
            }
            None => sources.await,
        }
    }

    pub fn cancel(&self) {
        self.own.cancel();
    }
}

impl CancellationObserver for TaskCancel {
    fn is_cancelled(&self) -> bool {
        TaskCancel::is_cancelled(self)
    }
    fn cancelled(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(TaskCancel::cancelled(self))
    }
}

pub struct BexThread {
    pub vm: BexVm,
    pub name: Option<String>,
    pub cancel: TaskCancel,
    pub(crate) host_environment: u64,
    pub(crate) finalizer_id: u64,
    pub(crate) entry_reservation: Option<Arc<bex_vm_types::trace::ReservedSpanData>>,
    pub sysop_cancel: CancellationToken,
    pub settles_future: Option<FutureId>,
    pub escaped_outcome: Option<bex_vm::telemetry::InvocationOutcome>,
    pub(crate) network_close: Option<crate::telemetry_network::NetworkClose>,
    pub(crate) parked: Option<crate::task_report::Parked>,
}

impl BexThread {
    pub fn new_root(vm: BexVm, cancel: TaskCancel) -> Self {
        Self {
            vm,
            name: None,
            cancel,
            host_environment: 0,
            finalizer_id: 0,
            entry_reservation: None,
            sysop_cancel: CancellationToken::new(),
            settles_future: None,
            escaped_outcome: None,
            network_close: None,
            parked: None,
        }
    }

    pub fn new_child(
        vm: BexVm,
        cancel: TaskCancel,
        name: Option<String>,
        settles_future: FutureId,
    ) -> Self {
        Self {
            vm,
            name,
            cancel,
            host_environment: 0,
            finalizer_id: 0,
            entry_reservation: None,
            sysop_cancel: CancellationToken::new(),
            settles_future: Some(settles_future),
            escaped_outcome: None,
            network_close: None,
            parked: Some(crate::task_report::Parked::Starting),
        }
    }

    pub fn vm_thread_settles_future(&self) -> Option<FutureId> {
        self.settles_future
    }

    pub fn vm_thread_abort_sysop(&mut self) {
        std::mem::replace(&mut self.sysop_cancel, CancellationToken::new()).cancel();
    }

    pub fn vm_thread_cancel(&self) -> &TaskCancel {
        &self.cancel
    }

    pub fn vm_thread_is_shielded(&self) -> bool {
        self.vm.any_frame_position(|function, pc| {
            let function = self.frame_function(function);
            match &function.bytecode.compact {
                Some(compact) => compact.pc_is_shielded(pc),
                None => function.bytecode.pc_is_shielded(pc),
            }
        })
    }

    fn frame_function(&self, function: HeapPtr) -> &::bex_vm_types::types::Function {
        use bex_vm::types::ObjectTrait as _;

        let resolved = match self.vm.get_object(function) {
            ::bex_vm_types::Object::GenericFunction(generic) => self
                .vm
                .generic_function_authored_ptr(generic)
                .and_then(|authored| self.vm.get_object(authored).as_function()),
            other => other.as_callable(),
        };
        resolved.unwrap_or_else(|err| unreachable!("a bytecode frame runs a callable: {err}"))
    }
}

impl RootHaver for BexThread {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            vm,
            name: _,
            cancel: _,
            host_environment: _,
            finalizer_id: _,
            entry_reservation: _,
            sysop_cancel: _,
            settles_future: _,
            escaped_outcome: _,
            network_close: _,
            parked: _,
        } = self;
        vm.visit_roots(visitor);
    }

    fn relocated(&mut self) {
        self.vm.relocated();
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

impl TlabHolder for BexThread {
    fn tlab(&self) -> &Tlab {
        self.vm.tlab()
    }

    fn tlab_mut(&mut self) -> &mut Tlab {
        self.vm.tlab_mut()
    }
}
