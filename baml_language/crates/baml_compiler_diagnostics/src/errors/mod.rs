mod name_error;
mod type_error;

pub use name_error::NameError;
pub use type_error::{ErrorContext, SpanContext, TypeError};
