use std::{future::Future, pin::Pin};

use crate::errors::VmRustFnError;

pub enum OpOutput<T> {
    Ready(Result<T, VmRustFnError>),
    Async(Pin<Box<dyn Future<Output = Result<T, VmRustFnError>> + Send>>),
}

impl<T> OpOutput<T> {
    pub fn ok(value: T) -> Self {
        Self::Ready(Ok(value))
    }

    pub fn err(error: impl Into<VmRustFnError>) -> Self {
        Self::Ready(Err(error.into()))
    }

    pub async fn resolve(self) -> Result<T, VmRustFnError> {
        match self {
            Self::Ready(result) => result,
            Self::Async(future) => future.await,
        }
    }
}

impl<T: Send + 'static> OpOutput<T> {
    pub fn async_op(
        future: impl Future<Output = Result<T, VmRustFnError>> + Send + 'static,
    ) -> Self {
        Self::Async(Box::pin(future))
    }
}
