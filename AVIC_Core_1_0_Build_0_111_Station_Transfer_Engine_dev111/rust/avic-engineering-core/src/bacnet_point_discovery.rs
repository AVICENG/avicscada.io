//! Rust-owned Niagara BACnet Point Manager Learn/Discover orchestration.
//!
//! The C Worker exposes generic Device.Object_List pages and raw ReadProperty
//! octets. Rust owns Learn object row selection and selects properties from
//! Niagara objectTypes.xml, tracks partial reads and promotes only complete rows.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const BACNET_POINT_DISCOVERY_MAX_OBJECTS: usize = 4096;
pub const BACNET_POINT_OBJECT_LIST_PAGE_LIMIT: u32 = 40;
pub const BACNET_WORKER_OBJECT_LIST_PAGE_COMMAND: &str = "read_object_list_page";
pub const BACNET_WORKER_PROPERTY_WIRE_COMMAND: &str = "read_property_wire";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetLearnPhase {
    Enumerating,
    ReadingProperties,
    Ready,
    Partial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnObjectId {
    pub object_type: u16,
    pub instance: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnReadRequest {
    pub device_instance: u32,
    pub object: BacnetLearnObjectId,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub timeout_ms: u32,
}

impl BacnetLearnReadRequest {
    pub fn worker_payload(&self) -> serde_json::Value {
        let mut payload = serde_json::json!({
            "device_instance": self.device_instance,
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
        BACNET_WORKER_PROPERTY_WIRE_COMMAND
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnObjectListPageRequest {
    pub device_instance: u32,
    pub offset: u32,
    pub limit: u32,
    pub timeout_ms: u32,
}

impl BacnetLearnObjectListPageRequest {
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
pub struct DiscoveredLearnObject {
    pub object: BacnetLearnObjectId,
    /// Exact BACnet application/context octets; semantic decoding is Rust-owned.
    pub properties: BTreeMap<u32, Vec<u8>>,
}

/// A completed Niagara Learn row enriched with the PointLearn.toTypes()
/// choices. It is still a proposal: selecting a writable type does not grant
/// command authority or bypass the Station Priority_Array ownership gate.

/// One explicit PointLearn acceptance choice. Every Station ownership field
/// is supplied by the caller's current signed Station selection, never by
/// the remote BACnet device or the C Worker response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnPointSelection {
    pub object: BacnetLearnObjectId,
    pub selected_type: crate::bacnet_point_manager::BacnetLearnPointType,
    pub point_id: String,
    pub point_revision: u64,
    pub network_id: String,
    pub driver_id: String,
    pub device_id: String,
    pub write_priority: u8,
    pub device_facets: Option<serde_json::Value>,
    pub property_facets: Option<serde_json::Value>,
    pub priority_array_state: crate::bacnet_point_manager::BacnetPriorityArrayState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetLearnCandidateRow {
    pub object: BacnetLearnObjectId,
    pub object_name: Option<String>,
    pub property_id: u32,
    pub descriptor: crate::bacnet_point_manager::BacnetLearnPropertyDescriptor,
    pub candidates: Vec<crate::bacnet_point_manager::BacnetLearnCandidate>,
}
impl BacnetLearnCandidateRow {
    /// Build the Niagara UX proposal input for the user's selected candidate.
    /// Selection is constrained to the candidate list computed from the actual
    /// BACnet wire value; final Station import still performs its own revision,
    /// identity and write-ownership validation.
    pub fn proposal_input(
        &self,
        device_instance: u32,
        selected_type: crate::bacnet_point_manager::BacnetLearnPointType,
        device_facets: Option<serde_json::Value>,
        property_facets: Option<serde_json::Value>,
        priority_array_state: crate::bacnet_point_manager::BacnetPriorityArrayState,
    ) -> Result<crate::bacnet_point_manager::BacnetLearnProposalInput, PointDiscoverError> {
        if device_instance > 4_194_302
            || !self
                .candidates
                .iter()
                .any(|candidate| candidate.point_type == selected_type)
        {
            return Err(PointDiscoverError::InvalidIdentity);
        }
        Ok(crate::bacnet_point_manager::BacnetLearnProposalInput {
            device_instance,
            object_type: self.object.object_type,
            object_instance: self.object.instance,
            object_name: self.object_name.clone(),
            property_id: self.property_id,
            array_index: self.descriptor.array_index,
            asn_type: Some(self.descriptor.asn_type),
            selected_type,
            device_facets,
            property_facets,
            priority_array_state,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetLearnError {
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
pub struct BacnetLearnJob {
    pub job_id: String,
    pub device_instance: u32,
    pub station_generation: u64,
    pub phase: BacnetLearnPhase,
    pub next_object_offset: u32,
    pub more_follows: bool,
    pub points: Vec<BacnetLearnObjectId>,
    pub completed: BTreeMap<BacnetLearnObjectId, BTreeMap<u32, Vec<u8>>>,
    pub failed: Vec<BacnetLearnObjectId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredPointProperty {
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub typed_value: Option<serde_json::Value>,
    pub wire_value: Option<Vec<u8>>,
    pub metadata: Option<crate::bacnet_manager_contract::BacnetPropertyInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointDiscoverError {
    InvalidIdentity,
    InvalidTimeout,
    InvalidResponse,
    UnsupportedProperty,
    WireDecodeFailed,
    StationModel(crate::station_model::StationModelError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointDiscoverPlan {
    pub device_instance: u32,
    pub object: BacnetLearnObjectId,
}

impl BacnetPointDiscoverPlan {
    pub fn new(
        device_instance: u32,
        object: BacnetLearnObjectId,
    ) -> Result<Self, PointDiscoverError> {
        if device_instance > 4_194_302
            || u32::from(object.object_type) >= 1024
            || object.instance > 4_194_302
        {
            return Err(PointDiscoverError::InvalidIdentity);
        }
        Ok(Self {
            device_instance,
            object,
        })
    }

    /// C executes one generic ReadPropertyMultiple ALL APDU. Rust owns the
    /// decision to try this path and the fallback if the service is rejected.
    pub fn rpm_all_worker_request(
        &self,
        timeout_ms: u32,
    ) -> Result<serde_json::Value, PointDiscoverError> {
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(PointDiscoverError::InvalidTimeout);
        }
        Ok(serde_json::json!({
            "device_instance": self.device_instance,
            "object_type": self.object.object_type,
            "object_instance": self.object.instance,
            "timeout_ms": timeout_ms,
        }))
    }

    pub const fn rpm_all_worker_command(&self) -> &'static str {
        "read_object_all_properties_rpm"
    }

    /// Niagara ObjectTypeList.getRequiredProperties() selects XML r="true".
    /// This fallback is used only after RPM ALL fails for the selected object.
    pub fn fallback_property_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<BacnetLearnReadRequest>, PointDiscoverError> {
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(PointDiscoverError::InvalidTimeout);
        }
        let required = crate::bacnet_object_type_catalog::required_property_ids(u32::from(
            self.object.object_type,
        ))
        .ok_or(PointDiscoverError::InvalidIdentity)?;
        Ok(required
            .iter()
            .map(|property_id| BacnetLearnReadRequest {
                device_instance: self.device_instance,
                object: self.object,
                property_id: *property_id,
                array_index: None,
                timeout_ms,
            })
            .collect())
    }

    /// Apply Niagara PropertyInfo to a generic RPM ALL response. C returns
    /// only decoded BACnet values; facet/ASN/enum/array semantics stay in Rust.
    pub fn enrich_rpm_all_response(
        &self,
        payload: &serde_json::Value,
    ) -> Result<Vec<DiscoveredPointProperty>, PointDiscoverError> {
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
            || payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.object_type))
            || payload
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.instance))
        {
            return Err(PointDiscoverError::InvalidResponse);
        }
        let rows = payload
            .get("properties")
            .and_then(serde_json::Value::as_array)
            .ok_or(PointDiscoverError::InvalidResponse)?;
        let mut properties = Vec::with_capacity(rows.len());
        for row in rows {
            let property_id = row
                .get("property_id")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(PointDiscoverError::InvalidResponse)?;
            let array_index = row
                .get("array_index")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            let status = row.get("status").and_then(serde_json::Value::as_str);
            let typed_value = if status == Some("success") {
                row.get("typed_value").cloned()
            } else {
                None
            };
            let metadata = crate::bacnet_property_metadata_catalog::find(
                u32::from(self.object.object_type),
                property_id,
            )
            .map(|item| item.to_property_info(8));
            properties.push(DiscoveredPointProperty {
                property_id,
                array_index,
                typed_value,
                wire_value: None,
                metadata,
            });
        }
        Ok(properties)
    }

    /// Attach metadata to one fallback raw ReadProperty response. The value
    /// octets are preserved for Station-side decoding and engineering facets.
    pub fn enrich_fallback_wire_response(
        &self,
        payload: &serde_json::Value,
    ) -> Result<DiscoveredPointProperty, PointDiscoverError> {
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
            || payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.object_type))
            || payload
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.instance))
        {
            return Err(PointDiscoverError::InvalidResponse);
        }
        let property_id = payload
            .get("property_id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(PointDiscoverError::InvalidResponse)?;
        if !crate::bacnet_object_type_catalog::required_property_ids(u32::from(
            self.object.object_type,
        ))
        .is_some_and(|ids| ids.contains(&property_id))
        {
            return Err(PointDiscoverError::UnsupportedProperty);
        }
        let wire_hex = payload
            .get("wire_hex")
            .and_then(serde_json::Value::as_str)
            .ok_or(PointDiscoverError::InvalidResponse)?;
        let wire_value =
            decode_wire_hex(wire_hex).map_err(|_| PointDiscoverError::WireDecodeFailed)?;
        let metadata = crate::bacnet_property_metadata_catalog::find(
            u32::from(self.object.object_type),
            property_id,
        )
        .map(|item| item.to_property_info(8));
        Ok(DiscoveredPointProperty {
            property_id,
            array_index: payload
                .get("array_index")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok()),
            typed_value: None,
            wire_value: Some(wire_value),
            metadata,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorityArraySupport {
    Present,
    Absent,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredFacetProperty {
    pub property_id: u32,
    pub name: String,
    pub wire_value: Vec<u8>,
    pub metadata: Option<crate::bacnet_manager_contract::BacnetPropertyInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointFacetPlan {
    pub device_instance: u32,
    pub object: BacnetLearnObjectId,
    pub values: BTreeMap<u32, Vec<u8>>,
    pub priority_array_support: Option<PriorityArraySupport>,
}

impl BacnetPointFacetPlan {
    pub fn new(
        device_instance: u32,
        object: BacnetLearnObjectId,
    ) -> Result<Self, PointDiscoverError> {
        if device_instance > 4_194_302
            || u32::from(object.object_type) >= 1024
            || object.instance > 4_194_302
        {
            return Err(PointDiscoverError::InvalidIdentity);
        }
        Ok(Self {
            device_instance,
            object,
            values: BTreeMap::new(),
            priority_array_support: None,
        })
    }

    pub fn pending_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<BacnetLearnReadRequest>, PointDiscoverError> {
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(PointDiscoverError::InvalidTimeout);
        }
        let properties = crate::bacnet_manager_contract::point_facet_probe_property_ids(u32::from(
            self.object.object_type,
        ));
        Ok(properties
            .into_iter()
            .filter(|property_id| !self.values.contains_key(property_id))
            .map(|property_id| BacnetLearnReadRequest {
                device_instance: self.device_instance,
                object: self.object,
                property_id,
                array_index: None,
                timeout_ms,
            })
            .collect())
    }

    pub fn record_wire_response(
        &mut self,
        payload: &serde_json::Value,
    ) -> Result<(), PointDiscoverError> {
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
            || payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.object_type))
            || payload
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.instance))
        {
            return Err(PointDiscoverError::InvalidResponse);
        }
        let property_id = payload
            .get("property_id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(PointDiscoverError::InvalidResponse)?;
        let allowed = crate::bacnet_manager_contract::point_facet_probe_property_ids(u32::from(
            self.object.object_type,
        ));
        if !allowed.contains(&property_id) {
            return Err(PointDiscoverError::UnsupportedProperty);
        }
        let wire_hex = payload
            .get("wire_hex")
            .and_then(serde_json::Value::as_str)
            .ok_or(PointDiscoverError::InvalidResponse)?;
        let bytes = decode_wire_hex(wire_hex).map_err(|_| PointDiscoverError::WireDecodeFailed)?;
        if bytes.is_empty() || self.values.contains_key(&property_id) {
            return Err(PointDiscoverError::InvalidResponse);
        }
        self.values.insert(property_id, bytes);
        Ok(())
    }

    /// The Niagara facet manager derives decimal precision from Resolution (106).
    pub fn derived_precision(&self) -> Option<u8> {
        let bytes = self.values.get(&106)?;
        let values = crate::bacnet_application_value::decode_application_values(bytes).ok()?;
        let resolution = match values.as_slice() {
            [crate::bacnet_application_value::BacnetApplicationValue::Real(value)] => {
                f64::from(*value)
            }
            [crate::bacnet_application_value::BacnetApplicationValue::Double(value)] => *value,
            _ => return None,
        };
        if !resolution.is_finite() || resolution <= 0.0 {
            return None;
        }
        let precision = (-resolution.log10() - 1.0e-6).ceil().clamp(0.0, 7.0);
        Some(precision as u8)
    }

    /// Niagara considers Priority_Array absent only on the explicit
    /// PROPERTY/UNKNOWN_PROPERTY BACnet error. Every other failure is unknown.
    pub fn priority_array_probe_request(
        &self,
        timeout_ms: u32,
    ) -> Result<Option<BacnetLearnReadRequest>, PointDiscoverError> {
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(PointDiscoverError::InvalidTimeout);
        }
        if !matches!(self.object.object_type, 2 | 5 | 19) {
            return Ok(None);
        }
        Ok(Some(BacnetLearnReadRequest {
            device_instance: self.device_instance,
            object: self.object,
            property_id: 87,
            array_index: Some(0),
            timeout_ms,
        }))
    }

    pub fn record_priority_array_probe(
        &mut self,
        payload: &serde_json::Value,
        unknown_property_error_class: u32,
        unknown_property_error_code: u32,
    ) -> Result<PriorityArraySupport, PointDiscoverError> {
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
            || payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.object_type))
            || payload
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.object.instance))
            || payload
                .get("property_id")
                .and_then(serde_json::Value::as_u64)
                != Some(87)
            || payload
                .get("array_index")
                .and_then(serde_json::Value::as_u64)
                != Some(0)
        {
            return Err(PointDiscoverError::InvalidResponse);
        }
        let result = if payload
            .get("wire_hex")
            .and_then(serde_json::Value::as_str)
            .is_some()
        {
            PriorityArraySupport::Present
        } else {
            let error_class = payload
                .get("error_class")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            let error_code = payload
                .get("error_code")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            if error_class == Some(unknown_property_error_class)
                && error_code == Some(unknown_property_error_code)
            {
                PriorityArraySupport::Absent
            } else {
                PriorityArraySupport::Unknown
            }
        };
        self.priority_array_support = Some(result);
        Ok(result)
    }

    pub fn discovered_facets(&self) -> Vec<DiscoveredFacetProperty> {
        self.values
            .iter()
            .map(|(property_id, wire_value)| {
                let metadata = crate::bacnet_property_metadata_catalog::find(
                    u32::from(self.object.object_type),
                    *property_id,
                );
                DiscoveredFacetProperty {
                    property_id: *property_id,
                    name: metadata
                        .map(|item| item.name.to_owned())
                        .unwrap_or_else(|| format!("property_{property_id}")),
                    wire_value: wire_value.clone(),
                    metadata: metadata.map(|item| item.to_property_info(8)),
                }
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetArrayExpansionPlan {
    pub device_instance: u32,
    pub object: BacnetLearnObjectId,
    pub property_id: u32,
    pub fixed_array_size: Option<u32>,
    pub element_count: Option<u32>,
    pub next_offset: u32,
    pub elements: BTreeMap<u32, Vec<u8>>,
    pub complete: bool,
}

impl BacnetArrayExpansionPlan {
    pub fn new(
        device_instance: u32,
        object: BacnetLearnObjectId,
        property_id: u32,
    ) -> Result<Self, PointDiscoverError> {
        if device_instance > 4_194_302
            || u32::from(object.object_type) >= 1024
            || object.instance > 4_194_302
        {
            return Err(PointDiscoverError::InvalidIdentity);
        }
        let metadata = crate::bacnet_property_metadata_catalog::find(
            u32::from(object.object_type),
            property_id,
        )
        .ok_or(PointDiscoverError::UnsupportedProperty)?;
        if metadata.asn_type != -2 {
            return Err(PointDiscoverError::UnsupportedProperty);
        }
        Ok(Self {
            device_instance,
            object,
            property_id,
            fixed_array_size: metadata.fixed_array_size,
            element_count: None,
            next_offset: 0,
            elements: BTreeMap::new(),
            complete: false,
        })
    }

    pub fn count_read(
        &self,
        timeout_ms: u32,
    ) -> Result<BacnetLearnReadRequest, PointDiscoverError> {
        if self.complete || !(100..=30_000).contains(&timeout_ms) {
            return Err(PointDiscoverError::InvalidTimeout);
        }
        Ok(BacnetLearnReadRequest {
            device_instance: self.device_instance,
            object: self.object,
            property_id: self.property_id,
            array_index: Some(0),
            timeout_ms,
        })
    }

    pub fn set_count_wire_hex(&mut self, wire_hex: &str) -> Result<(), PointDiscoverError> {
        if self.element_count.is_some() {
            return Err(PointDiscoverError::InvalidResponse);
        }
        let values = crate::bacnet_application_value::decode_application_values_hex(wire_hex)
            .map_err(|_| PointDiscoverError::WireDecodeFailed)?;
        let count = match values.as_slice() {
            [crate::bacnet_application_value::BacnetApplicationValue::Unsigned(value)] => {
                u32::try_from(*value).map_err(|_| PointDiscoverError::InvalidResponse)?
            }
            _ => return Err(PointDiscoverError::InvalidResponse),
        };
        if count > 1024 || self.fixed_array_size.is_some_and(|fixed| fixed != count) {
            return Err(PointDiscoverError::InvalidResponse);
        }
        self.element_count = Some(count);
        self.complete = count == 0;
        Ok(())
    }

    pub fn next_element_reads(
        &self,
        limit: u32,
        timeout_ms: u32,
    ) -> Result<Vec<BacnetLearnReadRequest>, PointDiscoverError> {
        let count = self
            .element_count
            .ok_or(PointDiscoverError::InvalidResponse)?;
        if self.complete || limit == 0 || limit > 32 {
            return Err(PointDiscoverError::InvalidResponse);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(PointDiscoverError::InvalidTimeout);
        }
        let end = self.next_offset.saturating_add(limit).min(count);
        Ok(((self.next_offset + 1)..=end)
            .map(|index| BacnetLearnReadRequest {
                device_instance: self.device_instance,
                object: self.object,
                property_id: self.property_id,
                array_index: Some(index),
                timeout_ms,
            })
            .collect())
    }

    pub fn accept_element_wire_page(
        &mut self,
        offset: u32,
        wire_values: &[String],
    ) -> Result<bool, PointDiscoverError> {
        let count = self
            .element_count
            .ok_or(PointDiscoverError::InvalidResponse)?;
        if self.complete
            || offset != self.next_offset
            || wire_values.is_empty()
            || wire_values.len() > 32
            || offset.saturating_add(wire_values.len() as u32) > count
        {
            return Err(PointDiscoverError::InvalidResponse);
        }
        for (index, wire_hex) in wire_values.iter().enumerate() {
            let array_index = offset + index as u32 + 1;
            let value =
                decode_wire_hex(wire_hex).map_err(|_| PointDiscoverError::WireDecodeFailed)?;
            if value.is_empty() || self.elements.insert(array_index, value).is_some() {
                return Err(PointDiscoverError::InvalidResponse);
            }
        }
        self.next_offset += wire_values.len() as u32;
        self.complete = self.next_offset == count;
        Ok(self.complete)
    }
}

fn niagara_learn_property_ids(object_type: u16) -> [u32; 3] {
    let discovery =
        crate::bacnet_manager_contract::niagara_point_learn_property_ids(u32::from(object_type));
    [77, discovery[0], discovery[1]]
}

impl BacnetLearnJob {
    pub fn new(
        job_id: impl Into<String>,
        device_instance: u32,
        station_generation: u64,
    ) -> Result<Self, BacnetLearnError> {
        let job_id = job_id.into();
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
        {
            return Err(BacnetLearnError::InvalidWireResponse);
        }
        if device_instance > 4_194_302 {
            return Err(BacnetLearnError::InvalidDeviceInstance);
        }
        if station_generation == 0 {
            return Err(BacnetLearnError::InvalidGeneration);
        }
        Ok(Self {
            job_id,
            device_instance,
            station_generation,
            phase: BacnetLearnPhase::Enumerating,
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
    ) -> Result<BacnetLearnObjectListPageRequest, BacnetLearnError> {
        if self.phase != BacnetLearnPhase::Enumerating
            || !self.more_follows
            || self.next_object_offset > BACNET_POINT_DISCOVERY_MAX_OBJECTS as u32
        {
            return Err(BacnetLearnError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(BacnetLearnError::InvalidTimeout);
        }
        Ok(BacnetLearnObjectListPageRequest {
            device_instance: self.device_instance,
            offset: self.next_object_offset,
            limit: BACNET_POINT_OBJECT_LIST_PAGE_LIMIT,
            timeout_ms,
        })
    }

    /// Consume generic Object_List results. Niagara Point Manager Learn keeps
    /// the device's object-list order and uses its type-specific two-property probe.
    pub fn accept_object_list_page_response(
        &mut self,
        payload: &serde_json::Value,
    ) -> Result<(), BacnetLearnError> {
        if self.phase != BacnetLearnPhase::Enumerating || !self.more_follows {
            return Err(BacnetLearnError::WrongPhase);
        }
        if payload
            .get("device_instance")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(self.device_instance))
        {
            return Err(BacnetLearnError::InvalidWireResponse);
        }
        let offset = payload
            .get("page_offset")
            .and_then(serde_json::Value::as_u64)
            .or_else(|| payload.get("offset").and_then(serde_json::Value::as_u64))
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(BacnetLearnError::InvalidWireResponse)?;
        if offset != self.next_object_offset {
            return Err(BacnetLearnError::InvalidPage);
        }
        let complete = payload
            .get("complete")
            .and_then(serde_json::Value::as_bool)
            .or_else(|| {
                payload
                    .get("has_more")
                    .and_then(serde_json::Value::as_bool)
                    .map(|more| !more)
            })
            .ok_or(BacnetLearnError::InvalidWireResponse)?;
        let objects = payload
            .get("objects")
            .and_then(serde_json::Value::as_array)
            .ok_or(BacnetLearnError::InvalidWireResponse)?;
        if objects.len() > BACNET_POINT_OBJECT_LIST_PAGE_LIMIT as usize
            || (!complete && objects.is_empty())
        {
            return Err(BacnetLearnError::InvalidPage);
        }
        for item in objects {
            let object_type = item
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u16::try_from(value).ok())
                .ok_or(BacnetLearnError::InvalidWireResponse)?;
            let instance = item
                .get("instance")
                .or_else(|| item.get("object_instance"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or(BacnetLearnError::InvalidWireResponse)?;
            if u32::from(object_type) >= 1024 || instance > 4_194_302 {
                return Err(BacnetLearnError::InvalidPointIdentity);
            }
            let point = BacnetLearnObjectId {
                object_type,
                instance,
            };
            if !self.points.contains(&point) {
                if self.points.len() >= BACNET_POINT_DISCOVERY_MAX_OBJECTS {
                    return Err(BacnetLearnError::TooManyObjects);
                }
                self.points.push(point);
            }
        }
        self.next_object_offset = self
            .next_object_offset
            .checked_add(objects.len() as u32)
            .ok_or(BacnetLearnError::InvalidPage)?;
        if self.next_object_offset > BACNET_POINT_DISCOVERY_MAX_OBJECTS as u32 {
            return Err(BacnetLearnError::TooManyObjects);
        }
        self.more_follows = !complete;
        if complete {
            self.phase = if self.points.is_empty() {
                BacnetLearnPhase::Ready
            } else {
                BacnetLearnPhase::ReadingProperties
            };
        }
        Ok(())
    }

    /// Select Niagara objectTypes.xml r="true" properties in source order.
    /// No property list or object type semantics are delegated to C.
    pub fn pending_property_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<BacnetLearnReadRequest>, BacnetLearnError> {
        if self.phase != BacnetLearnPhase::ReadingProperties {
            return Err(BacnetLearnError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(BacnetLearnError::InvalidTimeout);
        }
        let mut requests = Vec::new();
        for point in &self.points {
            if self.failed.contains(point) {
                continue;
            }
            let required = niagara_learn_property_ids(point.object_type);
            let completed = self.completed.get(point);
            for property_id in &required {
                if completed.is_some_and(|values| values.contains_key(property_id)) {
                    continue;
                }
                requests.push(BacnetLearnReadRequest {
                    device_instance: self.device_instance,
                    object: *point,
                    property_id: *property_id,
                    array_index: None,
                    timeout_ms,
                });
            }
        }
        Ok(requests)
    }

    pub fn record_property_wire_response(
        &mut self,
        point: BacnetLearnObjectId,
        payload: &serde_json::Value,
    ) -> Result<bool, BacnetLearnError> {
        if self.phase != BacnetLearnPhase::ReadingProperties {
            return Err(BacnetLearnError::WrongPhase);
        }
        if !self.points.contains(&point)
            || payload
                .get("device_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(self.device_instance))
            || payload
                .get("object_type")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(point.object_type))
            || payload
                .get("object_instance")
                .and_then(serde_json::Value::as_u64)
                != Some(u64::from(point.instance))
        {
            return Err(BacnetLearnError::UnknownPoint);
        }
        let property_id = payload
            .get("property_id")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(BacnetLearnError::InvalidWireResponse)?;
        let required = niagara_learn_property_ids(point.object_type);
        if !required.contains(&property_id) {
            return Err(BacnetLearnError::UnsupportedProperty);
        }
        let wire_hex = payload
            .get("wire_hex")
            .and_then(serde_json::Value::as_str)
            .ok_or(BacnetLearnError::InvalidWireResponse)?;
        let encoded = decode_wire_hex(wire_hex)?;
        if encoded.is_empty() {
            return Err(BacnetLearnError::EmptyProperty);
        }
        if encoded.len() > 65_536 {
            return Err(BacnetLearnError::PropertyTooLarge);
        }
        let properties = self.completed.entry(point).or_default();
        if properties.contains_key(&property_id) {
            return Err(BacnetLearnError::DuplicateProperty);
        }
        properties.insert(property_id, encoded);
        self.refresh_phase();
        Ok(matches!(
            self.phase,
            BacnetLearnPhase::Ready | BacnetLearnPhase::Partial
        ))
    }

    pub fn record_point_failure(
        &mut self,
        point: BacnetLearnObjectId,
    ) -> Result<bool, BacnetLearnError> {
        if self.phase != BacnetLearnPhase::ReadingProperties || !self.points.contains(&point) {
            return Err(BacnetLearnError::UnknownPoint);
        }
        self.completed.remove(&point);
        if !self.failed.contains(&point) {
            self.failed.push(point);
        }
        self.refresh_phase();
        Ok(matches!(
            self.phase,
            BacnetLearnPhase::Ready | BacnetLearnPhase::Partial
        ))
    }

    fn refresh_phase(&mut self) {
        let all_terminal = self.points.iter().all(|point| {
            self.failed.contains(point)
                || self.completed.get(point).is_some_and(|properties| {
                    niagara_learn_property_ids(point.object_type)
                        .iter()
                        .all(|id| properties.contains_key(id))
                })
        });
        if all_terminal {
            self.phase = if self.failed.is_empty() {
                BacnetLearnPhase::Ready
            } else {
                BacnetLearnPhase::Partial
            };
        }
    }

    pub fn ready_points(&self) -> Result<Vec<DiscoveredLearnObject>, BacnetLearnError> {
        if !matches!(
            self.phase,
            BacnetLearnPhase::Ready | BacnetLearnPhase::Partial
        ) {
            return Err(BacnetLearnError::WrongPhase);
        }
        Ok(self
            .points
            .iter()
            .filter_map(|point| {
                let properties = self.completed.get(point)?;
                let required = niagara_learn_property_ids(point.object_type);
                if !required.iter().all(|id| properties.contains_key(id)) {
                    return None;
                }
                Some(DiscoveredLearnObject {
                    object: *point,
                    properties: properties.clone(),
                })
            })
            .collect())
    }

    /// Convert completed Learn objects into Niagara Point Manager candidate
    /// rows. The name and selected Present_Value property are decoded from the
    /// exact wire bytes retained by Learn; property typing comes from the
    /// Niagara XML metadata catalog. Failed/incomplete objects are never
    /// promoted into candidate rows.
    pub fn candidate_rows(&self) -> Result<Vec<BacnetLearnCandidateRow>, BacnetLearnError> {
        if !matches!(
            self.phase,
            BacnetLearnPhase::Ready | BacnetLearnPhase::Partial
        ) {
            return Err(BacnetLearnError::WrongPhase);
        }
        let mut rows = Vec::new();
        for object in &self.points {
            let Some(properties) = self.completed.get(object) else {
                continue;
            };
            let required = niagara_learn_property_ids(object.object_type);
            if !required
                .iter()
                .all(|property_id| properties.contains_key(property_id))
            {
                continue;
            }
            let name_values = crate::bacnet_application_value::decode_application_values(
                properties
                    .get(&77)
                    .ok_or(BacnetLearnError::InvalidWireResponse)?,
            )
            .map_err(|_| BacnetLearnError::InvalidWireResponse)?;
            let object_name = match name_values.as_slice() {
                [crate::bacnet_application_value::BacnetApplicationValue::CharacterString {
                    encoding: 0,
                    bytes,
                }] => String::from_utf8(bytes.clone())
                    .ok()
                    .filter(|value| !value.trim().is_empty()),
                _ => None,
            };
            let property_id = required[1];
            let metadata = crate::bacnet_property_metadata_catalog::find(
                u32::from(object.object_type),
                property_id,
            );
            let value_bytes = properties
                .get(&property_id)
                .ok_or(BacnetLearnError::InvalidWireResponse)?;
            let values = crate::bacnet_application_value::decode_application_values(value_bytes)
                .map_err(|_| BacnetLearnError::InvalidWireResponse)?;
            let asn_type = match values.as_slice() {
                [crate::bacnet_application_value::BacnetApplicationValue::Null] => 0,
                [crate::bacnet_application_value::BacnetApplicationValue::Boolean(_)] => 1,
                [crate::bacnet_application_value::BacnetApplicationValue::Unsigned(_)] => 2,
                [crate::bacnet_application_value::BacnetApplicationValue::Signed(_)] => 3,
                [crate::bacnet_application_value::BacnetApplicationValue::Real(_)] => 4,
                [crate::bacnet_application_value::BacnetApplicationValue::Double(_)] => 5,
                [crate::bacnet_application_value::BacnetApplicationValue::OctetString(_)] => 6,
                [crate::bacnet_application_value::BacnetApplicationValue::CharacterString {
                    ..
                }] => 7,
                [crate::bacnet_application_value::BacnetApplicationValue::BitString { .. }] => 8,
                [crate::bacnet_application_value::BacnetApplicationValue::Enumerated(_)] => 9,
                [crate::bacnet_application_value::BacnetApplicationValue::Date(_)] => 10,
                [crate::bacnet_application_value::BacnetApplicationValue::Time(_)] => 11,
                [crate::bacnet_application_value::BacnetApplicationValue::ObjectIdentifier {
                    ..
                }] => 12,
                _ => metadata
                    .map(|item| item.asn_type as i16)
                    .filter(|value| *value == -2)
                    .unwrap_or(-1),
            };
            let descriptor = crate::bacnet_point_manager::BacnetLearnPropertyDescriptor {
                object_type: object.object_type,
                asn_type,
                property_info_type: metadata.map(|item| item.declared_type.to_owned()),
                array_index: None,
            };
            let candidates = descriptor.candidates();
            rows.push(BacnetLearnCandidateRow {
                object: *object,
                object_name,
                property_id,
                descriptor,
                candidates,
            });
        }
        Ok(rows)
    }

    /// Convert a user-confirmed selection batch into canonical Station
    /// Points. The operation is all-or-nothing in memory: duplicate Learn
    /// objects, point IDs, or BACnet object/property identities reject the
    /// whole batch. The caller must pass the returned points to the existing
    /// Station document CAS transaction; this method never persists them.
    pub fn materialize_station_points(
        &self,
        selections: &[BacnetLearnPointSelection],
    ) -> Result<Vec<crate::station_model::Point>, PointDiscoverError> {
        if !matches!(
            self.phase,
            BacnetLearnPhase::Ready | BacnetLearnPhase::Partial
        ) {
            return Err(PointDiscoverError::InvalidResponse);
        }
        let rows = self
            .candidate_rows()
            .map_err(|_| PointDiscoverError::InvalidResponse)?;
        let mut selected_objects = std::collections::BTreeSet::new();
        let mut selected_point_ids = std::collections::BTreeSet::new();
        let mut selected_bindings = std::collections::BTreeSet::new();
        let mut points = Vec::with_capacity(selections.len());

        for selection in selections {
            if !selected_objects.insert(selection.object)
                || !selected_point_ids.insert(selection.point_id.as_str())
            {
                return Err(PointDiscoverError::InvalidIdentity);
            }
            let row = rows
                .iter()
                .find(|row| row.object == selection.object)
                .ok_or(PointDiscoverError::InvalidIdentity)?;
            if !selected_bindings.insert((
                row.object.object_type,
                row.object.instance,
                row.property_id,
                row.descriptor.array_index,
            )) {
                return Err(PointDiscoverError::InvalidIdentity);
            }
            let input = row.proposal_input(
                self.device_instance,
                selection.selected_type,
                selection.device_facets.clone(),
                selection.property_facets.clone(),
                selection.priority_array_state,
            )?;
            let proposal = input
                .propose()
                .map_err(|_| PointDiscoverError::InvalidIdentity)?;
            let point = proposal
                .to_station_point(
                    selection.point_id.clone(),
                    selection.point_revision,
                    selection.network_id.clone(),
                    selection.driver_id.clone(),
                    selection.device_id.clone(),
                    selection.write_priority,
                )
                .map_err(|_| PointDiscoverError::InvalidIdentity)?;
            points.push(point);
        }
        Ok(points)
    }

    /// Build a complete proposed Station document for a confirmed Learn
    /// batch. Revisions and all canonical model links are validated before the
    /// caller hands the document to the Project Store's atomic CAS commit.
    /// No persistence, authorization or audit side effect occurs here.
    pub fn build_station_import_document(
        &self,
        current: &crate::station_model::StationDomainDocument,
        station_id: &str,
        selections: &[BacnetLearnPointSelection],
        precondition: &crate::station_model::StationWritePrecondition,
    ) -> Result<crate::station_model::StationDomainDocument, PointDiscoverError> {
        use crate::station_model::{validate_station_document, validate_station_write, PointOwner};

        if precondition.station_id != station_id {
            return Err(PointDiscoverError::InvalidIdentity);
        }
        let points = self.materialize_station_points(selections)?;
        let mut proposed = current.clone();
        let station = proposed
            .stations
            .iter_mut()
            .find(|station| station.id == station_id)
            .ok_or(PointDiscoverError::InvalidIdentity)?;

        let mut proxy_keys = BTreeSet::new();
        for existing in &station.points {
            if let Some(proxy) = &existing.bacnet_proxy {
                let network_id = match &existing.owner {
                    PointOwner::Physical { network_id, .. } => network_id.as_str(),
                    _ => return Err(PointDiscoverError::InvalidIdentity),
                };
                proxy_keys.insert((
                    network_id.to_owned(),
                    proxy.device_instance,
                    proxy.object_type,
                    proxy.object_instance,
                    proxy.property_id,
                    proxy.array_index,
                ));
            }
        }

        let mut point_ids: BTreeSet<String> = station
            .points
            .iter()
            .map(|point| point.id.clone())
            .collect();
        for point in points {
            let PointOwner::Physical {
                network_id,
                driver_id,
                device_id,
                ..
            } = &point.owner
            else {
                return Err(PointDiscoverError::InvalidIdentity);
            };
            let proxy = point
                .bacnet_proxy
                .as_ref()
                .ok_or(PointDiscoverError::InvalidIdentity)?;
            if !point_ids.insert(point.id.clone())
                || !proxy_keys.insert((
                    network_id.clone(),
                    proxy.device_instance,
                    proxy.object_type,
                    proxy.object_instance,
                    proxy.property_id,
                    proxy.array_index,
                ))
                || !station.networks.iter().any(|network| {
                    network.id == *network_id
                        && network.kind == crate::station_model::NetworkKind::Bacnet
                        && network.drivers.iter().any(|driver| {
                            driver.id == *driver_id
                                && driver.devices.iter().any(|device| device.id == *device_id)
                        })
                })
            {
                return Err(PointDiscoverError::InvalidIdentity);
            }
            station.points.push(point);
        }

        station.revision = station
            .revision
            .checked_add(1)
            .ok_or(PointDiscoverError::InvalidIdentity)?;
        proposed.revision = current
            .revision
            .checked_add(1)
            .ok_or(PointDiscoverError::InvalidIdentity)?;

        validate_station_document(&proposed).map_err(PointDiscoverError::StationModel)?;
        validate_station_write(current, &proposed, station_id, precondition)
            .map_err(PointDiscoverError::StationModel)?;
        Ok(proposed)
    }

    pub fn failed_points(&self) -> &[BacnetLearnObjectId] {
        &self.failed
    }
}

fn decode_wire_hex(hex: &str) -> Result<Vec<u8>, BacnetLearnError> {
    if hex.is_empty() || hex.len() % 2 != 0 || hex.len() > 131_072 {
        return Err(BacnetLearnError::InvalidWireResponse);
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        let high = digit(pair[0]).ok_or(BacnetLearnError::InvalidWireResponse)?;
        let low = digit(pair[1]).ok_or(BacnetLearnError::InvalidWireResponse)?;
        bytes.push((high << 4) | low);
    }
    Ok(bytes)
}
