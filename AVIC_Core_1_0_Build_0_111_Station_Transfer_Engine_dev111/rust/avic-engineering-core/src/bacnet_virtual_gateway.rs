//! Niagara BBacnetVirtualGateway / BBacnetVirtualObject /
//! BBacnetVirtualProperty contracts, ported as native Station-owned Rust.
//!
//! Niagara exposes virtual BACnet objects whose properties are dynamically
//! discovered, polled, subscribed and optionally writable. This module keeps
//! that surface separate from ordinary exported Station points. It models
//! the identity and authorization boundary only; APDU encoding and transport
//! remain in the BACnet C Worker.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BACNET_VIRTUAL_MAX_OBJECTS: usize = 4_096;
pub const BACNET_VIRTUAL_MAX_PROPERTIES: usize = 512;
pub const BACNET_VIRTUAL_MAX_ARRAY_ELEMENTS: u32 = 4_194_303;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetVirtualObjectId {
    pub object_type: u16,
    pub instance: u32,
}

impl BacnetVirtualObjectId {
    pub fn validate(self) -> Result<Self, BacnetVirtualError> {
        if self.object_type >= 1024 || self.instance > 4_194_302 {
            return Err(BacnetVirtualError::InvalidObjectId);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetVirtualQuality {
    Ok,
    Stale,
    Down,
    Fault,
    OutOfService,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetVirtualPollState {
    Disabled,
    PendingSubscribe,
    Subscribed,
    Polling,
    Unsubscribing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetVirtualPropertyBinding {
    /// Canonical Station point identity. Never derived from a remote APDU.
    pub station_point_id: String,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub writable: bool,
    pub use_facets: bool,
}

impl BacnetVirtualPropertyBinding {
    pub fn validate(&self) -> Result<(), BacnetVirtualError> {
        if self.station_point_id.is_empty() || self.station_point_id.len() > 256 {
            return Err(BacnetVirtualError::InvalidBinding);
        }
        if self.property_id > 4_194_303
            || self
                .array_index
                .is_some_and(|index| index > BACNET_VIRTUAL_MAX_ARRAY_ELEMENTS)
        {
            return Err(BacnetVirtualError::InvalidPropertyReference);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetVirtualProperty {
    pub binding: BacnetVirtualPropertyBinding,
    pub value: Option<serde_json::Value>,
    pub quality: BacnetVirtualQuality,
    pub poll_state: BacnetVirtualPollState,
    pub read_fault: Option<String>,
    pub write_fault: Option<String>,
    pub revision: u64,
}

impl BacnetVirtualProperty {
    pub fn validate(&self) -> Result<(), BacnetVirtualError> {
        self.binding.validate()?;
        if self.revision == 0
            || self.read_fault.as_ref().is_some_and(|s| s.len() > 1024)
            || self.write_fault.as_ref().is_some_and(|s| s.len() > 1024)
        {
            return Err(BacnetVirtualError::InvalidPropertyState);
        }
        if self.quality == BacnetVirtualQuality::Fault && self.read_fault.is_none() {
            return Err(BacnetVirtualError::MissingReadFault);
        }
        Ok(())
    }

    pub fn apply_read(
        &mut self,
        value: serde_json::Value,
        quality: BacnetVirtualQuality,
    ) -> Result<(), BacnetVirtualError> {
        if quality == BacnetVirtualQuality::Fault {
            return Err(BacnetVirtualError::MissingReadFault);
        }
        self.value = Some(value);
        self.quality = quality;
        self.read_fault = None;
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetVirtualError::RevisionExhausted)?;
        Ok(())
    }

    pub fn read_failed(&mut self, reason: impl Into<String>) -> Result<(), BacnetVirtualError> {
        let reason = reason.into();
        if reason.is_empty() || reason.len() > 1024 {
            return Err(BacnetVirtualError::InvalidFaultText);
        }
        self.read_fault = Some(reason);
        self.quality = BacnetVirtualQuality::Fault;
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetVirtualError::RevisionExhausted)?;
        Ok(())
    }

    pub fn write_failed(&mut self, reason: impl Into<String>) -> Result<(), BacnetVirtualError> {
        let reason = reason.into();
        if reason.is_empty() || reason.len() > 1024 {
            return Err(BacnetVirtualError::InvalidFaultText);
        }
        self.write_fault = Some(reason);
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetVirtualError::RevisionExhausted)?;
        Ok(())
    }

    pub fn write_confirmed(&mut self, value: serde_json::Value) -> Result<(), BacnetVirtualError> {
        self.value = Some(value);
        self.write_fault = None;
        self.quality = BacnetVirtualQuality::Ok;
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetVirtualError::RevisionExhausted)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetVirtualObject {
    pub object_id: BacnetVirtualObjectId,
    pub station_component_id: String,
    pub tuning_policy_name: Option<String>,
    pub write_priority: u8,
    pub prioritized_point: bool,
    pub quality: BacnetVirtualQuality,
    pub properties: BTreeMap<u32, BacnetVirtualProperty>,
    pub revision: u64,
}

impl BacnetVirtualObject {
    pub fn validate(&self) -> Result<(), BacnetVirtualError> {
        self.object_id.validate()?;
        if self.station_component_id.is_empty()
            || self.station_component_id.len() > 256
            || self.revision == 0
            || !(1..=16).contains(&self.write_priority)
            || self.properties.len() > BACNET_VIRTUAL_MAX_PROPERTIES
            || self
                .tuning_policy_name
                .as_ref()
                .is_some_and(|s| s.len() > 128)
        {
            return Err(BacnetVirtualError::InvalidObject);
        }
        for (property_id, property) in &self.properties {
            property.validate()?;
            if *property_id != property.binding.property_id {
                return Err(BacnetVirtualError::PropertyKeyMismatch);
            }
        }
        Ok(())
    }

    pub fn upsert_property(
        &mut self,
        property: BacnetVirtualProperty,
    ) -> Result<(), BacnetVirtualError> {
        property.validate()?;
        if self.properties.len() >= BACNET_VIRTUAL_MAX_PROPERTIES
            && !self.properties.contains_key(&property.binding.property_id)
        {
            return Err(BacnetVirtualError::PropertyCapacity);
        }
        self.properties
            .insert(property.binding.property_id, property);
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetVirtualError::RevisionExhausted)?;
        Ok(())
    }

    pub fn remove_property(&mut self, property_id: u32) -> Result<bool, BacnetVirtualError> {
        let removed = self.properties.remove(&property_id).is_some();
        if removed {
            self.revision = self
                .revision
                .checked_add(1)
                .ok_or(BacnetVirtualError::RevisionExhausted)?;
        }
        Ok(removed)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetVirtualGateway {
    pub gateway_id: String,
    pub station_id: String,
    pub generation: u64,
    pub audit_writes: bool,
    pub objects: BTreeMap<BacnetVirtualObjectId, BacnetVirtualObject>,
    pub revision: u64,
}

impl BacnetVirtualGateway {
    pub fn validate(&self) -> Result<(), BacnetVirtualError> {
        if self.gateway_id.is_empty()
            || self.gateway_id.len() > 128
            || self.station_id.is_empty()
            || self.station_id.len() > 128
            || self.generation == 0
            || self.revision == 0
            || self.objects.len() > BACNET_VIRTUAL_MAX_OBJECTS
        {
            return Err(BacnetVirtualError::InvalidGateway);
        }
        for (id, object) in &self.objects {
            object.validate()?;
            if *id != object.object_id {
                return Err(BacnetVirtualError::ObjectKeyMismatch);
            }
        }
        Ok(())
    }

    pub fn upsert_object(&mut self, object: BacnetVirtualObject) -> Result<(), BacnetVirtualError> {
        object.validate()?;
        if self.objects.len() >= BACNET_VIRTUAL_MAX_OBJECTS
            && !self.objects.contains_key(&object.object_id)
        {
            return Err(BacnetVirtualError::ObjectCapacity);
        }
        self.objects.insert(object.object_id, object);
        self.bump_revision()
    }

    pub fn remove_object(&mut self, id: BacnetVirtualObjectId) -> Result<bool, BacnetVirtualError> {
        let removed = self.objects.remove(&id).is_some();
        if removed {
            self.bump_revision()?;
        }
        Ok(removed)
    }

    fn bump_revision(&mut self) -> Result<(), BacnetVirtualError> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetVirtualError::RevisionExhausted)?;
        Ok(())
    }

    /// Build a Station-authoritative write plan. A remote object/property
    /// address is only a lookup key; the destination is always the signed
    /// Station point binding stored on this gateway.
    pub fn admit_property_write(
        &self,
        object_id: BacnetVirtualObjectId,
        property_id: u32,
        value: serde_json::Value,
        priority: Option<u8>,
        active_generation: u64,
        authorized: bool,
    ) -> Result<BacnetVirtualWritePlan, BacnetVirtualError> {
        if !authorized {
            return Err(BacnetVirtualError::Unauthorized);
        }
        if active_generation != self.generation {
            return Err(BacnetVirtualError::StaleGeneration);
        }
        let object = self
            .objects
            .get(&object_id)
            .ok_or(BacnetVirtualError::UnknownObject)?;
        let property = object
            .properties
            .get(&property_id)
            .ok_or(BacnetVirtualError::UnknownProperty)?;
        if !property.binding.writable {
            return Err(BacnetVirtualError::ReadOnlyProperty);
        }
        let selected_priority = priority.unwrap_or(object.write_priority);
        if !(1..=16).contains(&selected_priority) {
            return Err(BacnetVirtualError::InvalidPriority);
        }
        Ok(BacnetVirtualWritePlan {
            station_id: self.station_id.clone(),
            generation: self.generation,
            station_point_id: property.binding.station_point_id.clone(),
            object_id,
            property_id,
            array_index: property.binding.array_index,
            value,
            priority: selected_priority,
            audit_required: self.audit_writes,
            object_revision: object.revision,
            property_revision: property.revision,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetVirtualWritePlan {
    pub station_id: String,
    pub generation: u64,
    pub station_point_id: String,
    pub object_id: BacnetVirtualObjectId,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub value: serde_json::Value,
    pub priority: u8,
    pub audit_required: bool,
    pub object_revision: u64,
    pub property_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetVirtualError {
    InvalidGateway,
    InvalidObjectId,
    InvalidObject,
    InvalidBinding,
    InvalidPropertyReference,
    InvalidPropertyState,
    MissingReadFault,
    InvalidFaultText,
    ObjectKeyMismatch,
    PropertyKeyMismatch,
    ObjectCapacity,
    PropertyCapacity,
    RevisionExhausted,
    Unauthorized,
    StaleGeneration,
    UnknownObject,
    UnknownProperty,
    ReadOnlyProperty,
    InvalidPriority,
}
