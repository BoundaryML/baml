use baml_bridge::baml_value::internal::{__BamlValuePrivate, Reference};

use crate::{
    baml::spawn::CancelToken,
    vendor::trace::{Options, ReservedSpan, Selection},
};

#[derive(Clone, Default)]
pub struct BamlOptions {
    trace: Option<Selection>,
    cancel: Option<CancelToken>,
    timeout_ms: Option<u32>,
}
impl BamlOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn trace(mut self, trace: impl Into<Selection>) -> Self {
        self.trace = Some(trace.into());
        self
    }
    pub fn cancel(mut self, token: CancelToken) -> Self {
        self.cancel = Some(token);
        self
    }
    pub fn timeout_ms(mut self, timeout: u32) -> Self {
        self.timeout_ms = Some(timeout);
        self
    }
}
impl From<&BamlOptions> for BamlOptions {
    fn from(value: &BamlOptions) -> Self {
        value.clone()
    }
}
impl From<Options> for BamlOptions {
    fn from(value: Options) -> Self {
        Self::new().trace(value)
    }
}
impl From<&Options> for BamlOptions {
    fn from(value: &Options) -> Self {
        Self::new().trace(value.clone())
    }
}
impl From<ReservedSpan> for BamlOptions {
    fn from(value: ReservedSpan) -> Self {
        Self::new().trace(value)
    }
}
impl From<&ReservedSpan> for BamlOptions {
    fn from(value: &ReservedSpan) -> Self {
        Self::new().trace(value.clone())
    }
}
impl From<Selection> for BamlOptions {
    fn from(value: Selection) -> Self {
        Self::new().trace(value)
    }
}
impl From<&Selection> for BamlOptions {
    fn from(value: &Selection) -> Self {
        Self::new().trace(value.clone())
    }
}
impl From<CancelToken> for BamlOptions {
    fn from(value: CancelToken) -> Self {
        Self::new().cancel(value)
    }
}
impl From<&CancelToken> for BamlOptions {
    fn from(value: &CancelToken) -> Self {
        Self::new().cancel(value.clone())
    }
}

impl From<BamlOptions> for baml_bridge::invocation::InvocationOptions {
    fn from(value: BamlOptions) -> Self {
        let trace = value.trace.map(|trace| match trace {
            Selection::Options(value) => value.reference().clone(),
            Selection::ReservedSpan(value) => value.reference().clone(),
        });
        let cancel = value.cancel.map(|cancel| {
            std::sync::Arc::new(
                move |encoder: &mut baml_bridge::baml_value::internal::Encoder| {
                    cancel.to_baml(encoder)
                },
            ) as baml_bridge::invocation::CancelEncoder
        });
        Self::new(trace, cancel, value.timeout_ms)
    }
}
impl From<&BamlOptions> for baml_bridge::invocation::InvocationOptions {
    fn from(value: &BamlOptions) -> Self {
        value.clone().into()
    }
}
macro_rules! bridge_control {
    ($type:ty) => {
        impl From<$type> for baml_bridge::invocation::InvocationOptions {
            fn from(value: $type) -> Self {
                BamlOptions::from(value).into()
            }
        }
        impl From<&$type> for baml_bridge::invocation::InvocationOptions {
            fn from(value: &$type) -> Self {
                BamlOptions::from(value).into()
            }
        }
    };
}
bridge_control!(Options);
bridge_control!(ReservedSpan);
bridge_control!(Selection);
bridge_control!(CancelToken);
