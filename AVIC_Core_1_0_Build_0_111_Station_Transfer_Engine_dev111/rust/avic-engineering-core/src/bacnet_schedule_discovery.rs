//! Rust orchestration for Niagara BBacnetDiscoverSchedulesJob.
//!
//! The C Worker is limited to Device.Object_List and ReadProperty wire I/O.
//! This module owns discovery paging, Schedule-object filtering, requested
//! property selection, bounded response collection and promotion readiness.
//! Raw BACnet octets are retained for the Rust Schedule ASN.1 decoder.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const BACNET_SCHEDULE_OBJECT_TYPE: u16 = 17;
pub const BACNET_SCHEDULE_DISCOVERY_MAX_OBJECTS: usize = 4096;
pub const BACNET_SCHEDULE_DISCOVERY_MAX_PROPERTY_BYTES: usize = 65_536;
pub const BACNET_SCHEDULE_DISCOVERY_PROPERTIES: [u32; 10] =
    [77, 32, 123, 38, 54, 88, 81, 28, 85, 174];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleDiscoveryPhase {
    Enumerating,
    ReadingProperties,
    Ready,
    Partial,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteScheduleObjectId {
    pub object_type: u16,
    pub instance: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDiscoveryReadRequest {
    pub object: RemoteScheduleObjectId,
    pub property_id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredScheduleProperties {
    pub object: RemoteScheduleObjectId,
    /// BACnet application/context encoded octets, not JSON-decoded C values.
    pub properties: BTreeMap<u32, Vec<u8>>,
    pub missing_properties: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleDiscoveryError {
    InvalidJobId,
    InvalidDeviceInstance,
    InvalidGeneration,
    InvalidPage,
    TooManyObjects,
    DuplicateObjectPage,
    WrongPhase,
    UnknownSchedule,
    UnsupportedProperty,
    DuplicateProperty,
    PropertyTooLarge,
    EmptyProperty,
    InvalidScheduleIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleDiscoveryJob {
    pub job_id: String,
    pub device_instance: u32,
    pub station_generation: u64,
    pub phase: ScheduleDiscoveryPhase,
    pub next_page: u32,
    pub more_follows: bool,
    pub schedules: Vec<RemoteScheduleObjectId>,
    pub completed: BTreeMap<RemoteScheduleObjectId, BTreeMap<u32, Vec<u8>>>,
    pub failed: BTreeSet<RemoteScheduleObjectId>,
    #[serde(skip)]
    seen_objects: BTreeSet<RemoteScheduleObjectId>,
}

impl BacnetScheduleDiscoveryJob {
    pub fn new(
        job_id: impl Into<String>,
        device_instance: u32,
        station_generation: u64,
    ) -> Result<Self, ScheduleDiscoveryError> {
        let job_id = job_id.into();
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
        {
            return Err(ScheduleDiscoveryError::InvalidJobId);
        }
        if device_instance > 4_194_302 {
            return Err(ScheduleDiscoveryError::InvalidDeviceInstance);
        }
        if station_generation == 0 {
            return Err(ScheduleDiscoveryError::InvalidGeneration);
        }
        Ok(Self {
            job_id,
            device_instance,
            station_generation,
            phase: ScheduleDiscoveryPhase::Enumerating,
            next_page: 0,
            more_follows: true,
            schedules: Vec::new(),
            completed: BTreeMap::new(),
            failed: BTreeSet::new(),
            seen_objects: BTreeSet::new(),
        })
    }

    /// Accept one sequential page from the Device.Object_List read. Object
    /// order is preserved; only Schedule object identifiers are retained.
    pub fn accept_object_page(
        &mut self,
        page_index: u32,
        object_ids: &[RemoteScheduleObjectId],
        more_follows: bool,
    ) -> Result<(), ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::Enumerating {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if page_index != self.next_page {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        if !self.more_follows {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        for object in object_ids {
            if object.object_type != BACNET_SCHEDULE_OBJECT_TYPE {
                continue;
            }
            if object.instance > 4_194_302 {
                return Err(ScheduleDiscoveryError::InvalidScheduleIdentity);
            }
            if self.seen_objects.insert(*object) {
                if self.schedules.len() >= BACNET_SCHEDULE_DISCOVERY_MAX_OBJECTS {
                    return Err(ScheduleDiscoveryError::TooManyObjects);
                }
                self.schedules.push(*object);
            }
        }
        self.next_page = self.next_page.checked_add(1)
            .ok_or(ScheduleDiscoveryError::InvalidPage)?;
        self.more_follows = more_follows;
        if !more_follows {
            self.phase = if self.schedules.is_empty() {
                ScheduleDiscoveryPhase::Ready
            } else {
                ScheduleDiscoveryPhase::ReadingProperties
            };
        }
        Ok(())
    }

    /// Create the Niagara Schedule Creator property read sequence for each
    /// discovered object. The caller sends these through the BACnet client RPC.
    pub fn pending_reads(&self) -> Result<Vec<ScheduleDiscoveryReadRequest>, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::ReadingProperties {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        let mut requests = Vec::new();
        for object in &self.schedules {
            if self.completed.contains_key(object) || self.failed.contains(object) {
                continue;
            }
            for property_id in BACNET_SCHEDULE_DISCOVERY_PROPERTIES {
                requests.push(ScheduleDiscoveryReadRequest {
                    object: *object,
                    property_id,
                });
            }
        }
        Ok(requests)
    }

    /// Record a successful ReadProperty response. The original BACnet octets
    /// are preserved so Rust performs all Schedule ASN.1 semantic decoding.
    pub fn record_property(
        &mut self,
        object: RemoteScheduleObjectId,
        property_id: u32,
        encoded_value: Vec<u8>,
    ) -> Result<bool, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::ReadingProperties {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if !self.seen_objects.contains(&object) {
            return Err(ScheduleDiscoveryError::UnknownSchedule);
        }
        if !BACNET_SCHEDULE_DISCOVERY_PROPERTIES.contains(&property_id) {
            return Err(ScheduleDiscoveryError::UnsupportedProperty);
        }
        if encoded_value.is_empty() {
            return Err(ScheduleDiscoveryError::EmptyProperty);
        }
        if encoded_value.len() > BACNET_SCHEDULE_DISCOVERY_MAX_PROPERTY_BYTES {
            return Err(ScheduleDiscoveryError::PropertyTooLarge);
        }
        let properties = self.completed.entry(object).or_default();
        if properties.insert(property_id, encoded_value).is_some() {
            return Err(ScheduleDiscoveryError::DuplicateProperty);
        }
        let all_objects_complete = self.schedules.iter().all(|candidate| {
            self.completed.get(candidate).is_some_and(|values| {
                BACNET_SCHEDULE_DISCOVERY_PROPERTIES
                    .iter()
                    .all(|required| values.contains_key(required))
            }) || self.failed.contains(candidate)
        });
        if all_objects_complete {
            self.phase = if self.failed.is_empty() {
                ScheduleDiscoveryPhase::Ready
            } else {
                ScheduleDiscoveryPhase::Partial
            };
        }
        Ok(all_objects_complete)
    }

    /// A property read failure marks this remote Schedule incomplete; it never
    /// manufactures a default value or promotes a partially-read descriptor.
    pub fn record_schedule_failure(
        &mut self,
        object: RemoteScheduleObjectId,
    ) -> Result<bool, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::ReadingProperties {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if !self.seen_objects.contains(&object) {
            return Err(ScheduleDiscoveryError::UnknownSchedule);
        }
        self.completed.remove(&object);
        self.failed.insert(object);
        let all_objects_complete = self.schedules.iter().all(|candidate| {
            self.completed.get(candidate).is_some_and(|values| {
                BACNET_SCHEDULE_DISCOVERY_PROPERTIES
                    .iter()
                    .all(|required| values.contains_key(required))
            }) || self.failed.contains(candidate)
        });
        if all_objects_complete {
            self.phase = if self.failed.is_empty() {
                ScheduleDiscoveryPhase::Ready
            } else {
                ScheduleDiscoveryPhase::Partial
            };
        }
        Ok(all_objects_complete)
    }

    /// Only fully read remote objects are eligible for Niagara Schedule import.
    pub fn ready_descriptors(&self) -> Result<Vec<DiscoveredScheduleProperties>, ScheduleDiscoveryError> {
        if !matches!(self.phase, ScheduleDiscoveryPhase::Ready | ScheduleDiscoveryPhase::Partial) {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        Ok(self.schedules.iter().filter_map(|object| {
            let properties = self.completed.get(object)?;
            let missing_properties = BACNET_SCHEDULE_DISCOVERY_PROPERTIES
                .iter()
                .copied()
                .filter(|property| !properties.contains_key(property))
                .collect::<Vec<_>>();
            if !missing_properties.is_empty() {
                return None;
            }
            Some(DiscoveredScheduleProperties {
                object: *object,
                properties: properties.clone(),
                missing_properties,
            })
        }).collect())
    }

    pub fn failed_objects(&self) -> Vec<RemoteScheduleObjectId> {
        self.failed.iter().copied().collect()
    }
}
