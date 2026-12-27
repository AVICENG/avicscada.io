//! Native Rust Modbus domain contracts.
//!
//! Behavior-level port of the supplied Niagara Modbus modules. No Java,
//! JVM, Baja runtime, or C Modbus worker is part of this crate.

#![forbid(unsafe_code)]

pub mod address;
pub mod config;
pub mod server;
pub mod enums;
pub mod protocol;

pub use address::{AddressClass, AddressError, FlexAddress};
pub use enums::{AddressFormat, DataByteOrder, DataType, RegisterKind};
pub use protocol::{ReadRequest, TransportMode, WireError};
pub use config::{CommStatus, CommStatusDescription, PollConfigEntry, PollConfigError, PollConfigTable};
pub use server::{RegisterRangeEntry, RegisterRangeTable};
