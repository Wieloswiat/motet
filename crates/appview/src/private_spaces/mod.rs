//! Private Space authorization, credential acquisition, and snapshot verification.
//! The controlled directory serves index hints, not scene contents.
pub mod access;
pub(crate) mod continuation_wire;
pub mod credential;
pub(crate) mod entry;
pub(crate) mod read_wire;
pub mod snapshot;
