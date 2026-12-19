use crate::{capi, wire};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeySpace {
    Host,
    Engine,
}

impl KeySpace {
    pub(crate) fn of(handle_type: i32) -> Self {
        use wire::BamlHandleType as Kind;
        match Kind::try_from(handle_type) {
            Ok(Kind::HostValueCallable | Kind::HostValueOpaque) => Self::Host,
            Ok(
                Kind::HandleUnspecified
                | Kind::UntaggedBexHeap
                | Kind::FunctionRef
                | Kind::AdtMediaImage
                | Kind::AdtMediaAudio
                | Kind::AdtMediaVideo
                | Kind::AdtMediaPdf
                | Kind::AdtPromptAst
                | Kind::AdtTaggedHeapHandle
                | Kind::AdtFunctionSpec
                | Kind::AdtRuntimeValue
                | Kind::InvocationState
                | Kind::TraceReservation
                | Kind::HostValuePin,
            )
            | Err(_) => Self::Engine,
        }
    }
}

pub(crate) fn clone_engine_key(key: u64) -> Option<u64> {
    let api = capi::loaded_api()?;
    let mut cloned = 0;
    #[expect(unsafe_code)]
    let status = unsafe { (api.handle_clone)(key, &raw mut cloned) };
    (status == 0 && cloned != 0).then_some(cloned)
}

pub(crate) struct OwnedHandle(pub(crate) u64);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        release_engine_key(self.0);
    }
}

pub(crate) fn release_engine_key(key: u64) {
    if let Some(api) = capi::loaded_api() {
        #[expect(unsafe_code)]
        unsafe {
            (api.handle_release)(key);
        }
    }
}
