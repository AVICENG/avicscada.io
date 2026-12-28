//! Rust orchestration for Niagara BBacnetDiscoverSchedulesJob.
//!
//! The C Worker is limited to Device.Object_List and ReadProperty wire I/O.
//! Rust owns discovery paging, Schedule-object filtering, property selection,
//! bounded response collection and promotion readiness. Raw BACnet octets are
//! retained for the Rust Schedule ASN.1 decoder.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BACNET_SCHEDULE_OBJECT_TYPE: u16 = 17;
pub const BACNET_SCHEDULE_DISCOVERY_MAX_OBJECTS: usize = 4096;
pub const BACNET_SCHEDULE_DISCOVERY_MAX_PROPERTY_BYTES: usize = 65_536;
pub const BACNET_DEVICE_OBJECT_TYPE: u16 = 8;
pub const BACNET_PROPERTY_OBJECT_LIST: u32 = 76;
pub const BACNET_PROPERTY_OBJECT_NAME: u32 = 77;
pub const BACNET_PROPERTY_PROTOCOL_REVISION: u32 = 139;

/// Niagara BBacnetDiscoverSchedulesJob reads only the schedule discovery
/// columns; the full Weekly/Exception payload is fetched by Schedule Import.
pub fn niagara_schedule_discovery_property_ids(protocol_revision: u32) -> &'static [u32] {
    crate::bacnet_manager_contract::schedule_discovery_property_ids(
        BACNET_SCHEDULE_OBJECT_TYPE as u32,
        protocol_revision,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleDiscoveryPhase {
    Enumerating,
    ReadingProperties,
    Ready,
    Partial,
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
    pub array_index: Option<u32>,
    pub timeout_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectListPageRequest {
    pub device_instance: u32,
    pub offset: u32,
    pub limit: u32,
    pub timeout_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredScheduleProperties {
    pub object: RemoteScheduleObjectId,
    /// BACnet application/context encoded octets, not JSON-decoded C values.
    pub properties: BTreeMap<u32, Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleDiscoveryError {
    InvalidJobId,
    InvalidDeviceInstance,
    InvalidGeneration,
    InvalidTimeout,
    InvalidProtocolRevision,
    ProtocolRevisionUnavailable,
    InvalidPage,
    TooManyObjects,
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
    pub protocol_revision: Option<u32>,
    pub phase: ScheduleDiscoveryPhase,
    pub next_page: u32,
    pub more_follows: bool,
    pub schedules: Vec<RemoteScheduleObjectId>,
    pub completed: BTreeMap<RemoteScheduleObjectId, BTreeMap<u32, Vec<u8>>>,
    pub failed: Vec<RemoteScheduleObjectId>,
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
            protocol_revision: None,
            phase: ScheduleDiscoveryPhase::Enumerating,
            next_page: 0,
            more_follows: true,
            schedules: Vec::new(),
            completed: BTreeMap::new(),
            failed: Vec::new(),
        })
    }

    /// Accept one sequential page from the Device.Object_List read. Object
    /// order is preserved; only Schedule object identifiers are retained.
    /// First Niagara discovery reads from the remote Device object.
    /// The caller executes these through the generic BACnet ReadProperty RPC.
    pub fn device_metadata_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<ScheduleDiscoveryReadRequest>, ScheduleDiscoveryError> {
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(ScheduleDiscoveryError::InvalidTimeout);
        }
        Ok(vec![
            ScheduleDiscoveryReadRequest {
                object: RemoteScheduleObjectId {
                    object_type: BACNET_DEVICE_OBJECT_TYPE,
                    instance: self.device_instance,
                },
                property_id: BACNET_PROPERTY_PROTOCOL_REVISION,
                array_index: None,
                timeout_ms,
            },
            ScheduleDiscoveryReadRequest {
                object: RemoteScheduleObjectId {
                    object_type: BACNET_DEVICE_OBJECT_TYPE,
                    instance: self.device_instance,
                },
                property_id: BACNET_PROPERTY_OBJECT_LIST,
                array_index: Some(0),
                timeout_ms,
            },
        ])
    }

    /// The decoded Device.Protocol_Revision (139) selects Niagara's ordered
    /// Schedule discovery property set. Revision 4 enables Schedule_Default.
    pub fn set_protocol_revision(&mut self, revision: u32) -> Result<(), ScheduleDiscoveryError> {
        if revision > 255 {
            return Err(ScheduleDiscoveryError::InvalidProtocolRevision);
        }
        if self.phase != ScheduleDiscoveryPhase::Enumerating {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        self.protocol_revision = Some(revision);
        Ok(())
    }

    /// The C Worker reads only this bounded BACnet Object_List page.
    pub fn object_list_page_request(
        &self,
        offset: u32,
        limit: u32,
        timeout_ms: u32,
    ) -> Result<ObjectListPageRequest, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::Enumerating
            || limit == 0
            || limit > 32
            || offset > 4096
            || !(100..=30_000).contains(&timeout_ms)
        {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        Ok(ObjectListPageRequest {
            device_instance: self.device_instance,
            offset,
            limit,
            timeout_ms,
        })
    }

    pub fn accept_object_page(
        &mut self,
        page_index: u32,
        object_ids: &[RemoteScheduleObjectId],
        more_follows: bool,
    ) -> Result<(), ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::Enumerating || !self.more_follows {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if page_index != self.next_page {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        for object in object_ids {
            if object.object_type != BACNET_SCHEDULE_OBJECT_TYPE {
                continue;
            }
            if object.instance > 4_194_302 {
                return Err(ScheduleDiscoveryError::InvalidScheduleIdentity);
            }
            if !self.schedules.contains(object) {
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

    /// Create only the still-missing property reads. This is safe to resume
    /// after a worker restart because completed raw octets remain Station-owned.
    pub fn pending_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<ScheduleDiscoveryReadRequest>, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::ReadingProperties {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(ScheduleDiscoveryError::InvalidTimeout);
        }
        let revision = self.protocol_revision
            .ok_or(ScheduleDiscoveryError::ProtocolRevisionUnavailable)?;
        let mut requests = Vec::new();
        for object in &self.schedules {
            if self.failed.contains(object) {
                continue;
            }
            let completed = self.completed.get(object);
            for property_id in std::iter::once(BACNET_PROPERTY_OBJECT_NAME)
                .chain(niagara_schedule_discovery_property_ids(revision).iter().copied())
            {
                if completed.is_some_and(|values| values.contains_key(&property_id)) {
                    continue;
                }
                requests.push(ScheduleDiscoveryReadRequest {
                    object: *object,
                    property_id,
                    array_index: None,
                    timeout_ms,
                });
            }
        }
        Ok(requests)
    }

    /// Preserve original BACnet octets; Rust performs all semantic decoding.
    pub fn record_property(
        &mut self,
        object: RemoteScheduleObjectId,
        property_id: u32,
        encoded_value: Vec<u8>,
    ) -> Result<bool, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::ReadingProperties {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if !self.schedules.contains(&object) {
            return Err(ScheduleDiscoveryError::UnknownSchedule);
        }
        let revision = self.protocol_revision
            .ok_or(ScheduleDiscoveryError::ProtocolRevisionUnavailable)?;
        if property_id != BACNET_PROPERTY_OBJECT_NAME
            && !niagara_schedule_discovery_property_ids(revision).contains(&property_id) {
            return Err(ScheduleDiscoveryError::UnsupportedProperty);
        }
        if encoded_value.is_empty() {
            return Err(ScheduleDiscoveryError::EmptyProperty);
        }
        if encoded_value.len() > BACNET_SCHEDULE_DISCOVERY_MAX_PROPERTY_BYTES {
            return Err(ScheduleDiscoveryError::PropertyTooLarge);
        }
        let properties = self.completed.entry(object).or_default();
        if properties.contains_key(&property_id) {
            return Err(ScheduleDiscoveryError::DuplicateProperty);
        }
        properties.insert(property_id, encoded_value);
        self.refresh_phase();
        Ok(matches!(self.phase, ScheduleDiscoveryPhase::Ready | ScheduleDiscoveryPhase::Partial))
    }

    /// A failed read excludes this descriptor from promotion but does not
    /// discard other remote schedules in the same discovery batch.
    pub fn record_schedule_failure(
        &mut self,
        object: RemoteScheduleObjectId,
    ) -> Result<bool, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::ReadingProperties {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if !self.schedules.contains(&object) {
            return Err(ScheduleDiscoveryError::UnknownSchedule);
        }
        self.completed.remove(&object);
        if !self.failed.contains(&object) {
            self.failed.push(object);
        }
        self.refresh_phase();
        Ok(matches!(self.phase, ScheduleDiscoveryPhase::Ready | ScheduleDiscoveryPhase::Partial))
    }

    fn refresh_phase(&mut self) {
        let all_terminal = self.schedules.iter().all(|object| {
            self.failed.contains(object)
                || self.completed.get(object).is_some_and(|properties| {
                    properties.contains_key(&BACNET_PROPERTY_OBJECT_NAME)
                        && niagara_schedule_discovery_property_ids(
                            self.protocol_revision.unwrap_or(u32::MAX)
                        ).iter()
                            .all(|property| properties.contains_key(property))
                })
        });
        if all_terminal {
            self.phase = if self.failed.is_empty() {
                ScheduleDiscoveryPhase::Ready
            } else {
                ScheduleDiscoveryPhase::Partial
            };
        }
    }

    /// Only fully read remote objects are eligible for Niagara Schedule import.
    pub fn ready_descriptors(&self) -> Result<Vec<DiscoveredScheduleProperties>, ScheduleDiscoveryError> {
        if !matches!(self.phase, ScheduleDiscoveryPhase::Ready | ScheduleDiscoveryPhase::Partial) {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        Ok(self.schedules.iter().filter_map(|object| {
            let properties = self.completed.get(object)?;
            if !properties.contains_key(&BACNET_PROPERTY_OBJECT_NAME)
                || !niagara_schedule_discovery_property_ids(
                    self.protocol_revision.unwrap_or(u32::MAX)
                ).iter()
                    .all(|property| properties.contains_key(property))
            {
                return None;
            }
            Some(DiscoveredScheduleProperties {
                object: *object,
                properties: properties.clone(),
            })
        }).collect())
    }

    pub fn failed_objects(&self) -> &[RemoteScheduleObjectId] {
        &self.failed
    }
}
