//! AVIC Security Core.
//!
//! This crate is the Rust migration boundary for the former Python
//! avic_core.security and avic_core.audit domains. It contains framework-neutral
//! identity, authorization, audit and policy primitives.

pub mod audit;
pub mod identity;
pub mod rbac;
