//! Niagara BBacnetDiscoverConfigJob port.
//!
//! Niagara config discovery is deliberately broader than Schedule/Trend Log
//! discovery: every BACnet Object_List identifier is retained, including
//! unknown object types. Rust owns proposal construction and type metadata;
//! the C Worker only performs Object_List and ReadProperty wire operations.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const BACNET_CONFIG_DISCOVERY_MAX_OBJECTS: usize = 16_384;
pub const BACNET_CONFIG_DISCOVERY_MAX_TEXT: usize = 4_096;
pub const BACNET_CONFIG_DISCOVERY_OBJECT_NAME: u32 = 77;
pub const BACNET_CONFIG_DISCOVERY_DESCRIPTION: u32 = 28;
pub const BACNET_CONFIG_DISCOVERY_PRESENT_VALUE: u32 = 85;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigDiscoveryPhase {
    Enumerating,
    ReadingProperties,
    Ready,
    Partial,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetConfigObjectId {
    pub object_type: u16,
    pub instance: u32,
}

impl BacnetConfigObjectId {
    pub fn validate(self) -> Result<(), BacnetConfigDiscoveryError> {
        if self.object_type > 1023 || self.instance > 4_194_302 {
            Err(BacnetConfigDiscoveryError::InvalidObjectIdentifier)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigDiscoveryProperty {
    ObjectName,
    Description,
    PresentValue,
}

impl ConfigDiscoveryProperty {
    pub const fn property_id(self) -> u32 {
        match self {
            Self::ObjectName => BACNET_CONFIG_DISCOVERY_OBJECT_NAME,
            Self::Description => BACNET_CONFIG_DISCOVERY_DESCRIPTION,
            Self::PresentValue => BACNET_CONFIG_DISCOVERY_PRESENT_VALUE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigDiscoveryReadRequest {
    pub object: BacnetConfigObjectId,
    pub property: ConfigDiscoveryProperty,
    pub timeout_ms: u32,
}

impl ConfigDiscoveryReadRequest {
    pub fn worker_payload(&self, device_instance: u32) -> Value {
        serde_json::json!({
            "device_instance": device_instance,
            "object_type": self.object.object_type,
            "object_instance": self.object.instance,
            "property_id": self.property.property_id(),
            "timeout_ms": self.timeout_ms
        })
    }
    pub const fn worker_command(&self) -> &'static str {
        "read_property_wire"
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ConfigDiscoveryPropertyResult {
    Success { value: Value },
    Error { error_class: u16, error_code: u16 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetConfigDiscoveryCandidate {
    pub object: BacnetConfigObjectId,
    pub object_name: Option<String>,
    pub description: Option<String>,
    pub present_value: Option<Value>,
    pub property_results: BTreeMap<ConfigDiscoveryProperty, ConfigDiscoveryPropertyResult>,
    /// Niagara TypeInfo specs rendered from the Rust-owned PropertyInfo catalog.
    pub type_specifications: Vec<String>,
    pub accepted: bool,
}

impl BacnetConfigDiscoveryCandidate {
    pub fn is_partial(&self) -> bool {
        self.property_results
            .values()
            .any(|result| matches!(result, ConfigDiscoveryPropertyResult::Error { .. }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetConfigDiscoveryError {
    InvalidJobId,
    InvalidDevice,
    InvalidObjectIdentifier,
    InvalidTimeout,
    WrongPhase,
    Capacity,
    UnknownObject,
    DuplicatePropertyResult,
    InvalidPropertyValue,
    AlreadyAccepted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetConfigDiscoveryJob {
    pub job_id: String,
    pub device_instance: u32,
    pub generation: u64,
    pub phase: ConfigDiscoveryPhase,
    pub objects: BTreeSet<BacnetConfigObjectId>,
    pub candidates: BTreeMap<BacnetConfigObjectId, BacnetConfigDiscoveryCandidate>,
    pub ignored_invalid: u64,
}

impl BacnetConfigDiscoveryJob {
    pub fn new(
        job_id: impl Into<String>,
        device_instance: u32,
        generation: u64,
    ) -> Result<Self, BacnetConfigDiscoveryError> {
        let job_id = job_id.into();
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:. ".contains(&b))
        {
            return Err(BacnetConfigDiscoveryError::InvalidJobId);
        }
        if device_instance > 4_194_302 {
            return Err(BacnetConfigDiscoveryError::InvalidDevice);
        }
        if generation == 0 {
            return Err(BacnetConfigDiscoveryError::InvalidDevice);
        }
        Ok(Self {
            job_id,
            device_instance,
            generation,
            phase: ConfigDiscoveryPhase::Enumerating,
            objects: BTreeSet::new(),
            candidates: BTreeMap::new(),
            ignored_invalid: 0,
        })
    }

    /// Accept all valid identifiers from Object_List pages; unknown object
    /// types are intentionally preserved rather than filtered by UI support.
    pub fn record_object_list_page(
        &mut self,
        objects: &[BacnetConfigObjectId],
    ) -> Result<usize, BacnetConfigDiscoveryError> {
        if self.phase != ConfigDiscoveryPhase::Enumerating {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        let mut added = 0;
        for object in objects {
            if object.validate().is_err() {
                self.ignored_invalid = self.ignored_invalid.saturating_add(1);
                continue;
            }
            if !self.objects.contains(object)
                && self.objects.len() >= BACNET_CONFIG_DISCOVERY_MAX_OBJECTS
            {
                return Err(BacnetConfigDiscoveryError::Capacity);
            }
            if self.objects.insert(*object) {
                added += 1;
            }
        }
        Ok(added)
    }

    pub fn begin_property_reads(&mut self) -> Result<(), BacnetConfigDiscoveryError> {
        if self.phase != ConfigDiscoveryPhase::Enumerating {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        for object in &self.objects {
            let type_specifications =
                crate::bacnet_property_metadata_catalog::BACNET_NIAGARA_PROPERTY_CATALOG
                    .iter()
                    .filter(|metadata| metadata.object_type == u32::from(object.object_type))
                    .map(|metadata| {
                        format!(
                            "{}:{}:{}",
                            metadata.property_id, metadata.name, metadata.declared_type
                        )
                    })
                    .collect();
            self.candidates.insert(
                *object,
                BacnetConfigDiscoveryCandidate {
                    object: *object,
                    object_name: None,
                    description: None,
                    present_value: None,
                    property_results: BTreeMap::new(),
                    type_specifications,
                    accepted: false,
                },
            );
        }
        self.phase = ConfigDiscoveryPhase::ReadingProperties;
        Ok(())
    }

    pub fn pending_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<ConfigDiscoveryReadRequest>, BacnetConfigDiscoveryError> {
        if self.phase != ConfigDiscoveryPhase::ReadingProperties {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        if !(100..=30_000).contains(&timeout_ms) {
            return Err(BacnetConfigDiscoveryError::InvalidTimeout);
        }
        let mut reads = Vec::new();
        for (object, candidate) in &self.candidates {
            for property in [
                ConfigDiscoveryProperty::ObjectName,
                ConfigDiscoveryProperty::Description,
                ConfigDiscoveryProperty::PresentValue,
            ] {
                if !candidate.property_results.contains_key(&property) {
                    reads.push(ConfigDiscoveryReadRequest {
                        object: *object,
                        property,
                        timeout_ms,
                    });
                }
            }
        }
        Ok(reads)
    }

    pub fn record_property_result(
        &mut self,
        object: BacnetConfigObjectId,
        property: ConfigDiscoveryProperty,
        result: ConfigDiscoveryPropertyResult,
    ) -> Result<(), BacnetConfigDiscoveryError> {
        if self.phase != ConfigDiscoveryPhase::ReadingProperties {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        let candidate = self
            .candidates
            .get_mut(&object)
            .ok_or(BacnetConfigDiscoveryError::UnknownObject)?;
        if candidate.property_results.contains_key(&property) {
            return Err(BacnetConfigDiscoveryError::DuplicatePropertyResult);
        }
        if let ConfigDiscoveryPropertyResult::Success { value } = &result {
            match property {
                ConfigDiscoveryProperty::ObjectName | ConfigDiscoveryProperty::Description => {
                    let text = value
                        .as_str()
                        .ok_or(BacnetConfigDiscoveryError::InvalidPropertyValue)?;
                    if text.len() > BACNET_CONFIG_DISCOVERY_MAX_TEXT {
                        return Err(BacnetConfigDiscoveryError::InvalidPropertyValue);
                    }
                    if property == ConfigDiscoveryProperty::ObjectName {
                        candidate.object_name = Some(text.to_owned());
                    } else {
                        candidate.description = Some(text.to_owned());
                    }
                }
                ConfigDiscoveryProperty::PresentValue => {
                    if value.to_string().len() > 65_536 {
                        return Err(BacnetConfigDiscoveryError::InvalidPropertyValue);
                    }
                    candidate.present_value = Some(value.clone());
                }
            }
        }
        candidate.property_results.insert(property, result);
        Ok(())
    }

    pub fn complete(&mut self) -> Result<(), BacnetConfigDiscoveryError> {
        if self.phase != ConfigDiscoveryPhase::ReadingProperties {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        let complete = self
            .candidates
            .values()
            .all(|candidate| candidate.property_results.len() == 3);
        if !complete {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        self.phase = if self
            .candidates
            .values()
            .any(BacnetConfigDiscoveryCandidate::is_partial)
        {
            ConfigDiscoveryPhase::Partial
        } else {
            ConfigDiscoveryPhase::Ready
        };
        Ok(())
    }

    /// Acceptance marks a proposal only; Station's normal transaction must
    /// still create the configuration component and audit the operator action.
    pub fn accept(
        &mut self,
        object: BacnetConfigObjectId,
    ) -> Result<BacnetConfigDiscoveryCandidate, BacnetConfigDiscoveryError> {
        if !matches!(
            self.phase,
            ConfigDiscoveryPhase::Ready | ConfigDiscoveryPhase::Partial
        ) {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        let candidate = self
            .candidates
            .get_mut(&object)
            .ok_or(BacnetConfigDiscoveryError::UnknownObject)?;
        if candidate.accepted {
            return Err(BacnetConfigDiscoveryError::AlreadyAccepted);
        }
        candidate.accepted = true;
        Ok(candidate.clone())
    }

    pub fn cancel(&mut self) -> Result<(), BacnetConfigDiscoveryError> {
        if matches!(
            self.phase,
            ConfigDiscoveryPhase::Ready
                | ConfigDiscoveryPhase::Partial
                | ConfigDiscoveryPhase::Cancelled
        ) {
            return Err(BacnetConfigDiscoveryError::WrongPhase);
        }
        self.phase = ConfigDiscoveryPhase::Cancelled;
        self.candidates.clear();
        Ok(())
    }
}
