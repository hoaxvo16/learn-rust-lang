//! A tiny Redis-compatible server written in Rust.
//!
//! The crate is split into four small modules:
//!
//! * [`resp`] - parsing and encoding of the RESP wire protocol.
//! * [`store`] - the in-memory key/value store with expiry support.
//! * [`command`] - translation of client commands into replies.
//! * [`server`] - the TCP accept loop, one thread per client.

pub mod command;
pub mod resp;
pub mod server;
pub mod store;
