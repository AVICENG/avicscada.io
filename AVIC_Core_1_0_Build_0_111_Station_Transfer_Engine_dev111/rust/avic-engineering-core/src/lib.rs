//! AVIC canonical FBD type-system foundation.
//!
//! This crate is part of the Engineering Core, not the Station Runtime or
//! Supervisor. It validates immutable block/port contracts; it does not
//! execute graphs, schedule control tasks, or issue physical commands.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub mod ai_assistant;
pub mod durable_project_store;
pub mod interface_contracts;
pub mod project_model;
pub mod project_store;
pub mod station_model;
pub mod tree_api;

pub const FBD_TYPE_SCHEMA_VERSION: u16 = 1;
pub const MAX_TYPE_ID_BYTES: usize = 128;
pub const MAX_PORT_ID_BYTES: usize = 128;

