//! Rust-owned Niagara BACnet Point Manager Learn/Discover orchestration.
//!
//! The C Worker exposes generic Device.Object_List pages and raw ReadProperty
//! octets. Rust filters point object types, selects required properties from
//! Niagara objectTypes.xml, tracks partial reads and promotes only complete rows.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BACNET_POINT_DISCOVERY_MAX_OBJECTS: usize = 4096;
pub const BACNET_POINT_OBJECT_LIST_PAGE_LIMIT: u32 = 40;
pub const BACNET_WORKER_OBJECT_LIST_PAGE_COMMAND: &str = "read_object_list_page";
pub const BACNET_WORKER_PROPERTY_WIRE_COMMAND: &str = "read_property_wire";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointLearnPhase {
    Enumerating,
    ReadingProperties,
    Ready,
    Partial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetRemotePointId {
    pub object_type: u16,
    pub instance: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointLearnWorkerRequest {
    pub device_instance: u32,
    pub object: BacnetRemotePointId,
    pub property_id: u32,
    pub timeout_ms: u32,
}

impl PointLearnWorkerRequest {
    pub fn worker_payload(&self) -> serde_json::Value {
        serde_json::json!({
            "device_instance": self.device_instance,
            "object_type": self.object.object_type,
            "object_instance": self.object.instance,
            "property_id": self.property_id,
            "timeout_ms": self.timeout_ms,
        })
    }

    pub const fn worker_command(&self) -> &'static str {
        BACNET_WORKER_PROPERTY_WIRE_COMMAND
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointObjectListPageRequest {
    pub device_instance: u32,
    pub offset: u32,
    pub limit: u32,
    pub timeout_ms: u32,
}

impl PointObjectListPageRequest {
    pub fn worker_payload(&self) -> serde_json::Value {
        serde_json::json!({
            "device_instance": self.device_instance,
            "offset": self.offset,
            "limit": self.limit,
            "timeout_ms": self.timeout_ms,
        })
    }

    pub const fn worker_command(&self) -> &'static str {
        BACNET_WORKER_OBJECT_LIST_PAGE_COMMAND
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredPointProperties {
    pub object: BacnetRemotePointId,
    /// Exact BACnet application/context octets; semantic decoding is Rust-owned.
    pub properties: BTreeMap<u32, Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointLearnError {
    InvalidDeviceInstance,
    InvalidGeneration,
    InvalidTimeout,
    InvalidPage,
    TooManyObjects,
    InvalidPointIdentity,
    UnknownPoint,
    UnsupportedProperty,
    DuplicateProperty,
    EmptyProperty,
    PropertyTooLarge,
    InvalidWireResponse,
    WrongPhase,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointLearnJob {
    pub job_id: String,
    pub device_instance: u32,
    pub station_generation: u64,
    pub phase: PointLearnPhase,
    pub next_object_offset: u32,
    pub more_follows: bool,
    pub points: Vec<BacnetRemotePointId>,
    pub completed: BTreeMap<BacnetRemotePointId, BTreeMap<u32, Vec<u8>>>,
    pub failed: Vec<BacnetRemotePointId>,
}

impl BacnetPointLearnJob {
    pub fn new(
        job_id: impl Into<String>,
        device_instance: u32,
        station_generation: u64,
    ) -> Result<Self, PointLearnError> {
        let job_id = job_id.into();
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte)
            })
        {
            return Err(PointLearnError::InvalidWireResponse);
        }
        if device_instance > 4_194_302 {
            return Err(PointLearnError::InvalidDeviceInstance);
        }
        if station_generation == 0 {
            return Err(PointLearnError::InvalidGeneration);
        }
        Ok(Self {
            job_id,
            device_instance,
            station_generation,
            phase: PointLearnPhase::Enumerating,
            next_object_offset: 0,
            more_follows: true,
            points: Vec::new(),
            completed: BTreeMap::new(),
            failed: Vec::new(),
        })
    }

    pub fn object_list_page_request(
        &self,
        timeout_ms: u32,
    ) -> Result<PointObjectListPageRequest, PointLearnError> {
        if self.phase != PointLearnPhase::Enumerating
            || !self.more_follows
            || self.next_object_offset > BACNET_POINT_DISCOVERY_MAX_OBJECTS as u32
        {
            return Err(PointLearnError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(PointLearnError::InvalidTimeout);
        }
        Ok(PointObjectListPageRequest {
            device_instance: self.device_instance,
            offset: self.next_object_offset,
            limit: BACNET_POINT_OBJECT_LIST_PAGE_LIMIT,
            timeout_ms,
        })
    }

    /// Consume generic Object_List results. Only Niagara point object families
    /// enter Point Manager Learn; Schedule, Calendar and service objects do not.
    pub fn accept_object_list_page_response(
        &mut self,
        payload: &serde_json::Value,
    ) -> Result<(), PointLearnError> {
        if self.phase != PointLearnPhase::Enumerating || !self.more_follows {
            return Err(PointLearnError::WrongPhase);
        }
        if payload.get("device_instance").and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
        {
            return Err(PointLearnError::InvalidWireResponse);
        }
        let offset = payload.get("page_offset")
            .and_then(serde_json::Value::as_u64)
            .or_else(|| payload.get("offset").and_then(serde_json::Value::as_u64))
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(PointLearnError::InvalidWireResponse)?;
        if offset != self.next_object_offset {
            return Err(PointLearnError::InvalidPage);
        }
        let complete = payload.get("complete")
            .and_then(serde_json::Value::as_bool)
            .or_else(|| payload.get("has_more").and_then(serde_json::Value::as_bool).map(|more| !more))
            .ok_or(PointLearnError::InvalidWireResponse)?;
        let objects = payload.get("objects")
            .and_then(serde_json::Value::as_array)
            .ok_or(PointLearnError::InvalidWireResponse)?;
        if objects.len() > BACNET_POINT_OBJECT_LIST_PAGE_LIMIT as usize
            || (!complete && objects.is_empty())
        {
            return Err(PointLearnError::InvalidPage);
        }
        for item in objects {
            let object_type = item.get("object_type")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u16::try_from(value).ok())
                .ok_or(PointLearnError::InvalidWireResponse)?;
            let instance = item.get("instance")
                .or_else(|| item.get("object_instance"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(PointLearnError::InvalidWireResponse)?;
            if !crate::bacnet_object_type_catalog::is_point_object_type(u32::from(object_type)) {
                continue;
            }
            if instance > 4_194_302 {
                return Err(PointLearnError::InvalidPointIdentity);
            }
            let point = BacnetRemotePointId { object_type, instance };
            if !self.points.contains(&point) {
                if self.points.len() >= BACNET_POINT_DISCOVERY_MAX_OBJECTS {
                    return Err(PointLearnError::TooManyObjects);
                }
                self.points.push(point);
            }
        }
        self.next_object_offset = self.next_object_offset
            .checked_add(objects.len() as u32)
            .ok_or(PointLearnError::InvalidPage)?;
        if self.next_object_offset > BACNET_POINT_DISCOVERY_MAX_OBJECTS as u32 {
            return Err(PointLearnError::TooManyObjects);
        }
        self.more_follows = !complete;
        if complete {
            self.phase = if self.points.is_empty() {
                PointLearnPhase::Ready
            } else {
                PointLearnPhase::ReadingProperties
            };
        }
        Ok(())
    }

    /// Select Niagara objectTypes.xml r="true" properties in source order.
    /// No property list or object type semantics are delegated to C.
    pub fn pending_property_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<PointLearnWorkerRequest>, PointLearnError> {
        if self.phase != PointLearnPhase::ReadingProperties {
            return Err(PointLearnError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(PointLearnError::InvalidTimeout);
        }
        let mut requests = Vec::new();
        for point in &self.points {
            if self.failed.contains(point) {
                continue;
            }
            let required = crate::bacnet_object_type_catalog::required_property_ids(
                u32::from(point.object_type),
            ).ok_or(PointLearnError::InvalidPointIdentity)?;
            let completed = self.completed.get(point);
            for property_id in required {
                if completed.is_some_and(|values| values.contains_key(property_id)) {
                    continue;
                }
                requests.push(PointLearnWorkerRequest {
                    device_instance: self.device_instance,
                    object: *point,
                    property_id: *property_id,
                    timeout_ms,
                });
            }
        }
        Ok(requests)
    }

    pub fn record_property_wire_response(
        &mut self,
        point: BacnetRemotePointId,
        payload: &serde_json::Value,
    ) -> Result<bool, PointLearnError> {
        if self.phase != PointLearnPhase::ReadingProperties {
            return Err(PointLearnError::WrongPhase);
        }
        if !self.points.contains(&point)
            || payload.get("device_instance").and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.device_instance))
            || payload.get("object_type").and_then(serde_json::Value::as_u64)
                != Some(u64::from(point.object_type))
            || payload.get("object_instance").and_then(serde_json::Value::as_u64)
                != Some(u64::from(point.instance))
        {
            return Err(PointLearnError::UnknownPoint);
        }
        let property_id = payload.get("property_id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(PointLearnError::InvalidWireResponse)?;
        let required = crate::bacnet_object_type_catalog::required_property_ids(
            u32::from(point.object_type),
        ).ok_or(PointLearnError::InvalidPointIdentity)?;
        if !required.contains(&property_id) {
            return Err(PointLearnError::UnsupportedProperty);
        }
        let wire_hex = payload.get("wire_hex")
            .and_then(serde_json::Value::as_str)
            .ok_or(PointLearnError::InvalidWireResponse)?;
        let encoded = decode_wire_hex(wire_hex)?;
        if encoded.is_empty() {
            return Err(PointLearnError::EmptyProperty);
        }
        if encoded.len() > 65_536 {
            return Err(PointLearnError::PropertyTooLarge);
        }
        let properties = self.completed.entry(point).or_default();
        if properties.contains_key(&property_id) {
            return Err(PointLearnError::DuplicateProperty);
        }
        properties.insert(property_id, encoded);
        self.refresh_phase();
        Ok(matches!(self.phase, PointLearnPhase::Ready | PointLearnPhase::Partial))
    }

    pub fn record_point_failure(
        &mut self,
        point: BacnetRemotePointId,
    ) -> Result<bool, PointLearnError> {
        if self.phase != PointLearnPhase::ReadingProperties || !self.points.contains(&point) {
            return Err(PointLearnError::UnknownPoint);
        }
        self.completed.remove(&point);
        if !self.failed.contains(&point) {
            self.failed.push(point);
        }
        self.refresh_phase();
        Ok(matches!(self.phase, PointLearnPhase::Ready | PointLearnPhase::Partial))
    }

    fn refresh_phase(&mut self) {
        let all_terminal = self.points.iter().all(|point| {
            self.failed.contains(point)
                || self.completed.get(point).is_some_and(|properties| {
                    crate::bacnet_object_type_catalog::required_property_ids(
                        u32::from(point.object_type),
                    ).is_some_and(|required| required.iter().all(|id| properties.contains_key(id)))
                })
        });
        if all_terminal {
            self.phase = if self.failed.is_empty() {
                PointLearnPhase::Ready
            } else {
                PointLearnPhase::Partial
            };
        }
    }

    pub fn ready_points(&self) -> Result<Vec<DiscoveredPointProperties>, PointLearnError> {
        if !matches!(self.phase, PointLearnPhase::Ready | PointLearnPhase::Partial) {
            return Err(PointLearnError::WrongPhase);
        }
        Ok(self.points.iter().filter_map(|point| {
            let properties = self.completed.get(point)?;
            let required = crate::bacnet_object_type_catalog::required_property_ids(
                u32::from(point.object_type),
            )?;
            if !required.iter().all(|id| properties.contains_key(id)) {
                return None;
            }
            Some(DiscoveredPointProperties {
                object: *point,
                properties: properties.clone(),
            })
        }).collect())
    }

    pub fn failed_points(&self) -> &[BacnetRemotePointId] {
        &self.failed
    }
}

fn decode_wire_hex(hex: &str) -> Result<Vec<u8>, PointLearnError> {
    if hex.is_empty() || hex.len() % 2 != 0 || hex.len() > 131_072 {
        return Err(PointLearnError::InvalidWireResponse);
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        let high = digit(pair[0]).ok_or(PointLearnError::InvalidWireResponse)?;
        let low = digit(pair[1]).ok_or(PointLearnError::InvalidWireResponse)?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
}
