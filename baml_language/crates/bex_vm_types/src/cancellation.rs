use std::{future::Future, pin::Pin, sync::Arc};

use tokio_util::sync::CancellationToken;

pub trait CancellationObserver: Send + Sync {
    fn is_cancelled(&self) -> bool;
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

#[derive(Clone)]
pub enum CancellationSource {
    Token(CancellationToken),
    Observer(Arc<dyn CancellationObserver>),
}

impl std::fmt::Debug for CancellationSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancellationSource")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl From<CancellationToken> for CancellationSource {
    fn from(token: CancellationToken) -> Self {
        Self::Token(token)
    }
}

impl CancellationSource {
    pub fn is_cancelled(&self) -> bool {
        match self {
            Self::Token(token) => token.is_cancelled(),
            Self::Observer(source) => source.is_cancelled(),
        }
    }

    pub async fn cancelled(&self) {
        match self {
            Self::Token(token) => token.cancelled().await,
            Self::Observer(source) => source.cancelled().await,
        }
    }
}

#[derive(Debug)]
pub struct CancelTokenState {
    own: CancellationToken,
    inputs: Box<[CancellationSource]>,
}

impl CancelTokenState {
    pub fn new(own: CancellationToken, inputs: impl Into<Box<[CancellationSource]>>) -> Self {
        Self {
            own,
            inputs: inputs.into(),
        }
    }

    pub fn fresh() -> Self {
        Self::new(CancellationToken::new(), [])
    }

    pub fn sources(&self) -> impl Iterator<Item = CancellationSource> + '_ {
        std::iter::once(self.own.clone().into()).chain(self.inputs.iter().cloned())
    }

    pub fn is_cancelled(&self) -> bool {
        self.sources().any(|source| source.is_cancelled())
    }

    pub fn cancel(&self) -> bool {
        let was_cancelled = self.is_cancelled();
        self.own.cancel();
        !was_cancelled
    }

    pub fn measure(&self, meter: &mut crate::Meter) {
        meter.bytes(size_of_val(&*self.inputs));
    }
}
