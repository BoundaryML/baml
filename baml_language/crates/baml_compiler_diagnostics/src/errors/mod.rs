//! Compiler error types for BAML.
//!
//! This module provides the structured error types used by different compiler phases.
//! Each error type implements `ToDiagnostic` to convert to the unified `Diagnostic` type.
//!
//! ## Error Types
//!
//! - [`NameError`] - Name resolution errors (duplicates across files)

mod name_error;

pub use name_error::NameError;
