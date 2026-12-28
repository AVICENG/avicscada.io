//! Rust orchestration for Niagara BBacnetDiscoverSchedulesJob.
//!
//! The C Worker is limited to Device.Object_List and ReadProperty wire I/O.
//! Rust owns discovery paging, Schedule-object filtering, property selection,
//! bounded response collection and promotion readiness. Raw BACnet octets are
//! retained for the Rust Schedule ASN.1 decoder.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BACNET_SCHEDULE_OBJECT_TYPE: u16 = 17;
pub const BACNET_CALENDAR_OBJECT_TYPE: u16 = 6;
pub const BACNET_SCHEDULE_DISCOVERY_MAX_OBJECTS: usize = 4096;
pub const BACNET_SCHEDULE_DISCOVERY_MAX_PROPERTY_BYTES: usize = 65_536;
pub const BACNET_DEVICE_OBJECT_TYPE: u16 = 8;
pub const BACNET_PROPERTY_OBJECT_LIST: u32 = 76;
pub const BACNET_PROPERTY_OBJECT_NAME: u32 = 77;
pub const BACNET_PROPERTY_PROTOCOL_REVISION: u32 = 139;
pub const BACNET_WORKER_READ_PROPERTY_WIRE_COMMAND: &str = "read_property_wire";
pub const BACNET_WORKER_READ_OBJECT_LIST_PAGE_COMMAND: &str = "read_object_list_page";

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
    Cancelled,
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
impl ScheduleDiscoveryReadRequest {
    /// Build the exact generic C Worker command body. BACnet meaning stays in Rust.
    pub fn worker_payload(&self, device_instance: u32) -> serde_json::Value {
        let mut payload = serde_json::json!({
            "device_instance": device_instance,
            "object_type": self.object.object_type,
            "object_instance": self.object.instance,
            "property_id": self.property_id,
            "timeout_ms": self.timeout_ms,
        });
        if let Some(array_index) = self.array_index {
            payload["array_index"] = serde_json::json!(array_index);
        }
        payload
    }

    pub const fn worker_command(&self) -> &'static str {
        BACNET_WORKER_READ_PROPERTY_WIRE_COMMAND
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectListPageRequest {
    pub device_instance: u32,
    pub offset: u32,
    pub limit: u32,
    pub timeout_ms: u32,
}
impl ObjectListPageRequest {
    pub fn worker_payload(&self) -> serde_json::Value {
        serde_json::json!({
            "device_instance": self.device_instance,
            "offset": self.offset,
            "limit": self.limit,
            "timeout_ms": self.timeout_ms,
        })
    }

    pub const fn worker_command(&self) -> &'static str {
        BACNET_WORKER_READ_OBJECT_LIST_PAGE_COMMAND
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredScheduleProperties {
    pub object: RemoteScheduleObjectId,
    /// BACnet application/context encoded octets, not JSON-decoded C values.
    pub properties: BTreeMap<u32, Vec<u8>>,
}
impl DiscoveredScheduleProperties {
    /// Port of BScheduleCreator.getScheduleType: prefer Schedule_Default,
    /// then Present_Value, then resolve the first referenced local BACnet
    /// property through Niagara's objectTypes.xml ASN catalog.
    pub fn infer_schedule_value_type(
        &self,
    ) -> Option<crate::bacnet_server_schedule::ScheduleValueType> {
        use crate::bacnet_application_value::BacnetApplicationValue as Value;
        let application_tag = |property_id: u32| -> Option<u32> {
            let bytes = self.properties.get(&property_id)?;
            let values = crate::bacnet_application_value::decode_application_values(bytes).ok()?;
            let first = values.first()?;
            match first {
                Value::Null => None,
                Value::Boolean(_) => Some(1),
                Value::Unsigned(_) => Some(2),
                Value::Signed(_) => Some(3),
                Value::Real(_) => Some(4),
                Value::Double(_) => Some(5),
                Value::OctetString(_) => Some(6),
                Value::CharacterString { .. } => Some(7),
                Value::BitString { .. } => Some(8),
                Value::Enumerated(_) => Some(9),
                Value::Date(_) => Some(10),
                Value::Time(_) => Some(11),
                Value::ObjectIdentifier { .. } => Some(12),
                _ => None,
            }
        };
        for property_id in [174, 85] {
            if let Some(tag) = application_tag(property_id) {
                return crate::bacnet_server_schedule::niagara_schedule_value_type_from_application_tag(tag);
            }
        }
        let reference_values = self.properties.get(&54).and_then(|bytes| {
            crate::bacnet_application_value::decode_application_values(bytes).ok()
        })?;
        let reference =
            crate::bacnet_server_schedule::decode_niagara_schedule_object_property_reference(
                &reference_values,
            )?;
        let asn_type = crate::bacnet_niagara_property_catalog::niagara_property_asn_type(
            u32::from(reference.object_type),
            reference.property_id,
        )?;
        let tag = u32::try_from(asn_type).ok()?;
        crate::bacnet_server_schedule::niagara_schedule_value_type_from_application_tag(tag)
    }

    pub fn infer_component_kind(
        &self,
    ) -> Option<crate::bacnet_schedule_import::BacnetScheduleComponentKind> {
        use crate::bacnet_schedule_import::BacnetScheduleComponentKind as Component;
        use crate::bacnet_server_schedule::ScheduleValueType as ValueType;
        match self.infer_schedule_value_type()? {
            ValueType::Boolean => Some(Component::BooleanSchedule),
            ValueType::Real => Some(Component::NumericSchedule),
            ValueType::Unsigned | ValueType::Signed | ValueType::Enumerated => {
                Some(Component::EnumSchedule)
            }
            ValueType::String => Some(Component::StringSchedule),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleDiscoveryError {
    InvalidJobId,
    InvalidDeviceInstance,
    InvalidGeneration,
    StaleGeneration,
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
    InvalidWireResponse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetScheduleDiscoveryJob {
    pub job_id: String,
    pub device_instance: u32,
    pub station_generation: u64,
    pub protocol_revision: Option<u32>,
    pub phase: ScheduleDiscoveryPhase,
    pub next_object_offset: u32,
    pub more_follows: bool,
    pub schedules: Vec<RemoteScheduleObjectId>,
    pub calendars: Vec<RemoteScheduleObjectId>,
    pub completed: BTreeMap<RemoteScheduleObjectId, BTreeMap<u32, Vec<u8>>>,
    pub failed: Vec<RemoteScheduleObjectId>,
}

/// Niagara BBacnetScheduleImportManager expands one selected Schedule after
/// the discovery table is populated. The C Worker receives only these generic
/// ReadProperty requests; Rust owns count paging and import lifecycle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleProgramReadPlan {
    pub device_instance: u32,
    pub object: RemoteScheduleObjectId,
    pub next_exception_offset: u32,
    pub exception_count: Option<u32>,
    pub complete: bool,
}

fn decode_unsigned_count_wire_hex(hex: &str) -> Result<u32, ScheduleDiscoveryError> {
    let values = crate::bacnet_application_value::decode_application_values_hex(hex)
        .map_err(|_| ScheduleDiscoveryError::InvalidWireResponse)?;
    match values.as_slice() {
        [crate::bacnet_application_value::BacnetApplicationValue::Unsigned(value)] => {
            u32::try_from(*value).map_err(|_| ScheduleDiscoveryError::InvalidPage)
        }
        _ => Err(ScheduleDiscoveryError::InvalidWireResponse),
    }
}

impl ScheduleProgramReadPlan {
    pub fn new(
        device_instance: u32,
        object: RemoteScheduleObjectId,
    ) -> Result<Self, ScheduleDiscoveryError> {
        if device_instance > 4_194_302
            || object.object_type != BACNET_SCHEDULE_OBJECT_TYPE
            || object.instance > 4_194_302
        {
            return Err(ScheduleDiscoveryError::InvalidScheduleIdentity);
        }
        Ok(Self {
            device_instance,
            object,
            next_exception_offset: 0,
            exception_count: None,
            complete: false,
        })
    }

    /// Weekly_Schedule (123), Effective_Period (32), then the
    /// Exception_Schedule array count (38[0]).
    pub fn initial_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<ScheduleDiscoveryReadRequest>, ScheduleDiscoveryError> {
        if self.complete {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(ScheduleDiscoveryError::InvalidTimeout);
        }
        Ok([(123, None), (32, None), (38, Some(0))]
            .into_iter()
            .map(|(property_id, array_index)| ScheduleDiscoveryReadRequest {
                object: self.object,
                property_id,
                array_index,
                timeout_ms,
            })
            .collect())
    }

    pub fn set_exception_count_wire_hex(
        &mut self,
        wire_hex: &str,
    ) -> Result<(), ScheduleDiscoveryError> {
        self.set_exception_count(decode_unsigned_count_wire_hex(wire_hex)?)
    }

    pub fn set_exception_count(&mut self, count: u32) -> Result<(), ScheduleDiscoveryError> {
        if self.complete || self.exception_count.is_some() || count > 256 {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        self.exception_count = Some(count);
        if count == 0 {
            self.complete = true;
        }
        Ok(())
    }

    /// Return the next bounded indexed Exception_Schedule page. BACnet array
    /// index zero is the count; event entries begin at index one.
    pub fn next_exception_page(
        &self,
        limit: u32,
        timeout_ms: u32,
    ) -> Result<Vec<ScheduleDiscoveryReadRequest>, ScheduleDiscoveryError> {
        let count = self
            .exception_count
            .ok_or(ScheduleDiscoveryError::WrongPhase)?;
        if self.complete || limit == 0 || limit > 16 {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(ScheduleDiscoveryError::InvalidTimeout);
        }
        let end = self.next_exception_offset.saturating_add(limit).min(count);
        Ok(((self.next_exception_offset + 1)..=end)
            .map(|index| ScheduleDiscoveryReadRequest {
                object: self.object,
                property_id: 38,
                array_index: Some(index),
                timeout_ms,
            })
            .collect())
    }

    /// Decode raw event octets in Rust before advancing the indexed page cursor.
    pub fn accept_exception_wire_page(
        &mut self,
        offset: u32,
        wire_values: &[String],
    ) -> Result<(bool, Vec<Vec<u8>>), ScheduleDiscoveryError> {
        if wire_values.is_empty() || wire_values.len() > 16 {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        let decoded = wire_values
            .iter()
            .map(|hex| decode_wire_hex(hex))
            .collect::<Result<Vec<_>, _>>()?;
        let complete = self.accept_exception_page(offset, decoded.len() as u32)?;
        Ok((complete, decoded))
    }

    pub fn accept_exception_page(
        &mut self,
        offset: u32,
        item_count: u32,
    ) -> Result<bool, ScheduleDiscoveryError> {
        let count = self
            .exception_count
            .ok_or(ScheduleDiscoveryError::WrongPhase)?;
        if self.complete
            || offset != self.next_exception_offset
            || item_count == 0
            || item_count > 16
            || offset.saturating_add(item_count) > count
        {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        self.next_exception_offset += item_count;
        self.complete = self.next_exception_offset == count;
        Ok(self.complete)
    }
}

/// Niagara Calendar Import reads Date_List array count and then bounded,
/// one-based CalendarEntry values. Calendar decoding remains Rust-owned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarDateListReadPlan {
    pub device_instance: u32,
    pub object: RemoteScheduleObjectId,
    pub entry_count: Option<u32>,
    pub next_offset: u32,
    pub complete: bool,
}

impl CalendarDateListReadPlan {
    pub fn new(
        device_instance: u32,
        object: RemoteScheduleObjectId,
    ) -> Result<Self, ScheduleDiscoveryError> {
        if device_instance > 4_194_302 || object.object_type != 6 || object.instance > 4_194_302 {
            return Err(ScheduleDiscoveryError::InvalidScheduleIdentity);
        }
        Ok(Self {
            device_instance,
            object,
            entry_count: None,
            next_offset: 0,
            complete: false,
        })
    }

    pub fn count_read(
        &self,
        timeout_ms: u32,
    ) -> Result<ScheduleDiscoveryReadRequest, ScheduleDiscoveryError> {
        if self.complete || !(100..=30_000).contains(&timeout_ms) {
            return Err(ScheduleDiscoveryError::InvalidTimeout);
        }
        Ok(ScheduleDiscoveryReadRequest {
            object: self.object,
            property_id: 23,
            array_index: Some(0),
            timeout_ms,
        })
    }

    pub fn set_entry_count_wire_hex(
        &mut self,
        wire_hex: &str,
    ) -> Result<(), ScheduleDiscoveryError> {
        self.set_entry_count(decode_unsigned_count_wire_hex(wire_hex)?)
    }

    pub fn set_entry_count(&mut self, count: u32) -> Result<(), ScheduleDiscoveryError> {
        if self.entry_count.is_some() || count > 512 {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        self.entry_count = Some(count);
        self.complete = count == 0;
        Ok(())
    }

    pub fn next_page(
        &self,
        limit: u32,
        timeout_ms: u32,
    ) -> Result<Vec<ScheduleDiscoveryReadRequest>, ScheduleDiscoveryError> {
        let count = self.entry_count.ok_or(ScheduleDiscoveryError::WrongPhase)?;
        if self.complete || limit == 0 || limit > 32 {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(ScheduleDiscoveryError::InvalidTimeout);
        }
        let end = self.next_offset.saturating_add(limit).min(count);
        Ok(((self.next_offset + 1)..=end)
            .map(|index| ScheduleDiscoveryReadRequest {
                object: self.object,
                property_id: 23,
                array_index: Some(index),
                timeout_ms,
            })
            .collect())
    }

    /// Decode raw Date_List CalendarEntry octets in Rust before advancing.
    pub fn accept_wire_page(
        &mut self,
        offset: u32,
        wire_values: &[String],
    ) -> Result<(bool, Vec<Vec<u8>>), ScheduleDiscoveryError> {
        if wire_values.is_empty() || wire_values.len() > 32 {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        let decoded = wire_values
            .iter()
            .map(|hex| decode_wire_hex(hex))
            .collect::<Result<Vec<_>, _>>()?;
        let complete = self.accept_page(offset, decoded.len() as u32)?;
        Ok((complete, decoded))
    }

    pub fn accept_page(
        &mut self,
        offset: u32,
        item_count: u32,
    ) -> Result<bool, ScheduleDiscoveryError> {
        let count = self.entry_count.ok_or(ScheduleDiscoveryError::WrongPhase)?;
        if self.complete
            || offset != self.next_offset
            || item_count == 0
            || item_count > 32
            || offset.saturating_add(item_count) > count
        {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        self.next_offset += item_count;
        self.complete = self.next_offset == count;
        Ok(self.complete)
    }
}

fn decode_wire_hex(hex: &str) -> Result<Vec<u8>, ScheduleDiscoveryError> {
    if hex.is_empty()
        || hex.len() % 2 != 0
        || hex.len() > BACNET_SCHEDULE_DISCOVERY_MAX_PROPERTY_BYTES * 2
    {
        return Err(ScheduleDiscoveryError::InvalidWireResponse);
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        let high = digit(pair[0]).ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
        let low = digit(pair[1]).ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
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
            || !job_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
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
            next_object_offset: 0,
            more_follows: true,
            schedules: Vec::new(),
            calendars: Vec::new(),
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
        Ok(vec![ScheduleDiscoveryReadRequest {
            object: RemoteScheduleObjectId {
                object_type: BACNET_DEVICE_OBJECT_TYPE,
                instance: self.device_instance,
            },
            property_id: BACNET_PROPERTY_PROTOCOL_REVISION,
            array_index: None,
            timeout_ms,
        }])
    }

    /// Decode the generic C Worker wire response for Device.Protocol_Revision.
    pub fn record_protocol_revision_wire_hex(
        &mut self,
        wire_hex: &str,
    ) -> Result<(), ScheduleDiscoveryError> {
        let values = crate::bacnet_application_value::decode_application_values_hex(wire_hex)
            .map_err(|_| ScheduleDiscoveryError::InvalidWireResponse)?;
        match values.as_slice() {
            [crate::bacnet_application_value::BacnetApplicationValue::Unsigned(value)] => {
                let revision = u32::try_from(*value)
                    .map_err(|_| ScheduleDiscoveryError::InvalidProtocolRevision)?;
                self.set_protocol_revision(revision)
            }
            _ => Err(ScheduleDiscoveryError::InvalidProtocolRevision),
        }
    }

    /// Consume the C Worker's generic Object_List page response.
    pub fn accept_object_list_page_response(
        &mut self,
        payload: &serde_json::Value,
    ) -> Result<(), ScheduleDiscoveryError> {
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
        {
            return Err(ScheduleDiscoveryError::InvalidWireResponse);
        }
        let offset = payload
            .get("page_offset")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
        let complete = payload
            .get("complete")
            .and_then(serde_json::Value::as_bool)
            .ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
        let objects = payload
            .get("objects")
            .and_then(serde_json::Value::as_array)
            .ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
        let mut decoded = Vec::with_capacity(objects.len());
        for object in objects {
            let object_type = object
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u16::try_from(value).ok())
                .ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
            let instance = object
                .get("instance")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
            decoded.push(RemoteScheduleObjectId {
                object_type,
                instance,
            });
        }
        self.accept_object_page(offset, &decoded, complete)
    }

    /// Consume a generic raw ReadProperty response and preserve its exact
    /// BACnet octets in the Station-owned discovery record.
    pub fn record_property_wire_response(
        &mut self,
        object: RemoteScheduleObjectId,
        payload: &serde_json::Value,
    ) -> Result<bool, ScheduleDiscoveryError> {
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
            || payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(object.object_type))
            || payload
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(object.instance))
        {
            return Err(ScheduleDiscoveryError::InvalidWireResponse);
        }
        let property_id = payload
            .get("property_id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
        let wire_hex = payload
            .get("wire_hex")
            .and_then(serde_json::Value::as_str)
            .ok_or(ScheduleDiscoveryError::InvalidWireResponse)?;
        self.record_property(object, property_id, decode_wire_hex(wire_hex)?)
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
        limit: u32,
        timeout_ms: u32,
    ) -> Result<ObjectListPageRequest, ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::Enumerating
            || limit == 0
            || limit > 32
            || self.next_object_offset > 4096
        {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(ScheduleDiscoveryError::InvalidTimeout);
        }
        Ok(ObjectListPageRequest {
            device_instance: self.device_instance,
            offset: self.next_object_offset,
            limit,
            timeout_ms,
        })
    }

    pub fn accept_object_page(
        &mut self,
        offset: u32,
        object_ids: &[RemoteScheduleObjectId],
        complete: bool,
    ) -> Result<(), ScheduleDiscoveryError> {
        if self.phase != ScheduleDiscoveryPhase::Enumerating || !self.more_follows {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        if offset != self.next_object_offset || object_ids.len() > 32 {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        let next_offset = self
            .next_object_offset
            .checked_add(object_ids.len() as u32)
            .filter(|value| *value <= 4096)
            .ok_or(ScheduleDiscoveryError::TooManyObjects)?;
        if !complete && object_ids.is_empty() {
            return Err(ScheduleDiscoveryError::InvalidPage);
        }
        for object in object_ids {
            if !matches!(
                object.object_type,
                BACNET_SCHEDULE_OBJECT_TYPE | BACNET_CALENDAR_OBJECT_TYPE
            ) {
                continue;
            }
            if object.instance > 4_194_302 {
                return Err(ScheduleDiscoveryError::InvalidScheduleIdentity);
            }
            let already_present = if object.object_type == BACNET_SCHEDULE_OBJECT_TYPE {
                self.schedules.contains(object)
            } else {
                self.calendars.contains(object)
            };
            if !already_present {
                if self.schedules.len() + self.calendars.len()
                    >= BACNET_SCHEDULE_DISCOVERY_MAX_OBJECTS
                {
                    return Err(ScheduleDiscoveryError::TooManyObjects);
                }
                if object.object_type == BACNET_SCHEDULE_OBJECT_TYPE {
                    self.schedules.push(*object);
                } else {
                    self.calendars.push(*object);
                }
            }
        }
        self.next_object_offset = next_offset;
        self.more_follows = !complete;
        if complete {
            self.phase = if self.schedules.is_empty() && self.calendars.is_empty() {
                ScheduleDiscoveryPhase::Ready
            } else {
                ScheduleDiscoveryPhase::ReadingProperties
            };
        }
        Ok(())
    }

    /// Cancel this Station-owned discovery generation. Any late Worker
    /// response must be rejected by the caller before it reaches this job.
    pub fn cancel(&mut self, active_generation: u64) -> Result<(), ScheduleDiscoveryError> {
        if active_generation != self.station_generation {
            return Err(ScheduleDiscoveryError::StaleGeneration);
        }
        if matches!(
            self.phase,
            ScheduleDiscoveryPhase::Ready
                | ScheduleDiscoveryPhase::Partial
                | ScheduleDiscoveryPhase::Cancelled
        ) {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        self.phase = ScheduleDiscoveryPhase::Cancelled;
        self.more_follows = false;
        Ok(())
    }

    pub fn fence_generation(&self, active_generation: u64) -> Result<(), ScheduleDiscoveryError> {
        if self.station_generation != active_generation {
            Err(ScheduleDiscoveryError::StaleGeneration)
        } else {
            Ok(())
        }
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
        let revision = self
            .protocol_revision
            .ok_or(ScheduleDiscoveryError::ProtocolRevisionUnavailable)?;
        let mut requests = Vec::new();
        for object in self.schedules.iter().chain(self.calendars.iter()) {
            if self.failed.contains(object) {
                continue;
            }
            let completed = self.completed.get(object);
            let properties: Vec<u32> = if object.object_type == BACNET_SCHEDULE_OBJECT_TYPE {
                std::iter::once(BACNET_PROPERTY_OBJECT_NAME)
                    .chain(
                        niagara_schedule_discovery_property_ids(revision)
                            .iter()
                            .copied(),
                    )
                    .collect()
            } else {
                vec![BACNET_PROPERTY_OBJECT_NAME, 28]
            };
            for property_id in properties {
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
        if !self.schedules.contains(&object) && !self.calendars.contains(&object) {
            return Err(ScheduleDiscoveryError::UnknownSchedule);
        }
        let revision = self
            .protocol_revision
            .ok_or(ScheduleDiscoveryError::ProtocolRevisionUnavailable)?;
        let supported = if object.object_type == BACNET_SCHEDULE_OBJECT_TYPE {
            niagara_schedule_discovery_property_ids(revision).contains(&property_id)
        } else {
            property_id == 28
        };
        if property_id != BACNET_PROPERTY_OBJECT_NAME && !supported {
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
        Ok(matches!(
            self.phase,
            ScheduleDiscoveryPhase::Ready | ScheduleDiscoveryPhase::Partial
        ))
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
        if !self.schedules.contains(&object) && !self.calendars.contains(&object) {
            return Err(ScheduleDiscoveryError::UnknownSchedule);
        }
        self.completed.remove(&object);
        if !self.failed.contains(&object) {
            self.failed.push(object);
        }
        self.refresh_phase();
        Ok(matches!(
            self.phase,
            ScheduleDiscoveryPhase::Ready | ScheduleDiscoveryPhase::Partial
        ))
    }

    fn refresh_phase(&mut self) {
        let all_objects = self.schedules.iter().chain(self.calendars.iter());
        let all_terminal = all_objects.clone().all(|object| {
            self.failed.contains(object)
                || self.completed.get(object).is_some_and(|properties| {
                    properties.contains_key(&BACNET_PROPERTY_OBJECT_NAME)
                        && if object.object_type == BACNET_SCHEDULE_OBJECT_TYPE {
                            self.protocol_revision.is_some_and(|revision| {
                                niagara_schedule_discovery_property_ids(revision)
                                    .iter()
                                    .all(|property| properties.contains_key(property))
                            })
                        } else {
                            properties.contains_key(&28)
                        }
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
    pub fn ready_descriptors(
        &self,
    ) -> Result<Vec<DiscoveredScheduleProperties>, ScheduleDiscoveryError> {
        if !matches!(
            self.phase,
            ScheduleDiscoveryPhase::Ready | ScheduleDiscoveryPhase::Partial
        ) {
            return Err(ScheduleDiscoveryError::WrongPhase);
        }
        Ok(self
            .schedules
            .iter()
            .chain(self.calendars.iter())
            .filter_map(|object| {
                let properties = self.completed.get(object)?;
                let complete = properties.contains_key(&BACNET_PROPERTY_OBJECT_NAME)
                    && if object.object_type == BACNET_SCHEDULE_OBJECT_TYPE {
                        self.protocol_revision.is_some_and(|revision| {
                            niagara_schedule_discovery_property_ids(revision)
                                .iter()
                                .all(|property| properties.contains_key(property))
                        })
                    } else {
                        properties.contains_key(&28)
                    };
                if !complete {
                    return None;
                }
                Some(DiscoveredScheduleProperties {
                    object: *object,
                    properties: properties.clone(),
                })
            })
            .collect())
    }

    pub fn failed_objects(&self) -> &[RemoteScheduleObjectId] {
        &self.failed
    }

    pub fn calendar_objects(&self) -> &[RemoteScheduleObjectId] {
        &self.calendars
    }
}
