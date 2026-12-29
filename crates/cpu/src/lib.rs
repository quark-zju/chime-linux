//! Portable CPU inference for the original Chime keyboard weights.
//!
//! [`Model`] borrows packed tensor data. Create a [`State`] with
//! [`Model::forward`] and clone it to explore alternative next tokens.
#![deny(unsafe_code)]

mod beam;
mod forward;
mod model;
mod quant;

pub use beam::Backend;
pub use forward::State;
pub use model::Model;
