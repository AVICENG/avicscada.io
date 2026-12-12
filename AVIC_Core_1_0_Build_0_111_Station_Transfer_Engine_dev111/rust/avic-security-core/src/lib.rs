//! AVIC Security Core.
//!
//! This crate provides the native identity, authorization, audit and policy
//! primitives shared by the Rust Engineering Core and trusted host services.

pub mod audit;
pub mod certificate;
pub mod identity;
pub mod identity_store;

#[cfg(target_os = "linux")]
pub mod linux_key_provider;
pub mod object_permissions;
pub mod niagara_permissions;
pub mod object_slot_security;
pub mod niagara_security_document;
pub mod rbac;
pub mod secret_store;
pub mod role_delegation;
pub mod role_management;

#[cfg(windows)]
pub mod windows_key_protection;

#[cfg(windows)]
pub mod windows_service_identity;

#[cfg(windows)]
pub mod windows_identity_file;
