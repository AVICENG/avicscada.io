//! AVIC Security Core.
//!
//! This crate is the Rust migration boundary for the former Python
//! avic_core.security domain. It contains framework-neutral identity,
//! authorization and policy primitives; HTTP/session persistence is migrated
//! in separate reviewed stages.

pub mod rbac;
