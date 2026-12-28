//! Niagara BBacnetDiscoverDevicesJob / BDiscoveryDevice and
//! BBacnetDeviceManager Learn/Accept workflow, implemented in Rust.
//!
//! The C Worker supplies decoded I-Am fields and the link-layer source
//! address. Rust applies the Niagara device/network range filters, retains
//! duplicate announcements for operator review, and promotes a row only
//! through an explicit Station acceptance operation.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const BACNET_DEVICE_DISCOVERY_MAX_ROWS: usize = 8_192;
pub const BACNET_DEVICE_DISCOVERY_DEFAULT_LOW: u32 = 0;
pub const BACNET_DEVICE_DISCOVERY_DEFAULT_HIGH: u32 = 4_194_302;
pub const BACNET_DEVICE_DISCOVERY_MAX_WAIT_MS: u32 = 120_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", content = "network_numbers", rename_all = "snake_case")]
pub enum BacnetDiscoveryNetworkFilter {
    All,
    Selected(Vec<u16>),
}

impl BacnetDiscoveryNetworkFilter {
    pub fn validate(&self) -> Result<(), BacnetDeviceDiscoveryError> {
        if let Self::Selected(networks) = self {
            if networks.is_empty()
                || networks.iter().any(|network| *network > 65_534)
                || networks.iter().copied().collect::<BTreeSet<_>>().len() != networks.len()
            {
                return Err(BacnetDeviceDiscoveryError::InvalidNetworkFilter);
            }
        }
        Ok(())
    }

    pub fn includes(&self, network_number: u16) -> bool {
        match self {
            Self::All => true,
            Self::Selected(networks) => networks.contains(&network_number),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceDiscoveryConfig {
    pub device_low_limit: u32,
    pub device_high_limit: u32,
    pub networks: BacnetDiscoveryNetworkFilter,
    pub wait_response_ms: u32,
}

impl Default for BacnetDeviceDiscoveryConfig {
    fn default() -> Self {
        Self {
            device_low_limit: BACNET_DEVICE_DISCOVERY_DEFAULT_LOW,
            device_high_limit: BACNET_DEVICE_DISCOVERY_DEFAULT_HIGH,
            networks: BacnetDiscoveryNetworkFilter::All,
            wait_response_ms: 4_000,
        }
    }
}

impl BacnetDeviceDiscoveryConfig {
    pub fn validate(&self) -> Result<(), BacnetDeviceDiscoveryError> {
        if self.device_low_limit > self.device_high_limit
            || self.device_high_limit > BACNET_DEVICE_DISCOVERY_DEFAULT_HIGH
            || !(100..=BACNET_DEVICE_DISCOVERY_MAX_WAIT_MS).contains(&self.wait_response_ms)
        {
            return Err(BacnetDeviceDiscoveryError::InvalidConfiguration);
        }
        self.networks.validate()
    }

    pub fn includes(&self, device_instance: u32, network_number: u16) -> bool {
        device_instance >= self.device_low_limit
            && device_instance <= self.device_high_limit
            && self.networks.includes(network_number)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDiscoveryLinkLayer {
    Ip,
    Ethernet,
    Mstp,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDiscoveryAddress {
    pub network_number: u16,
    pub link_layer: BacnetDiscoveryLinkLayer,
    /// Raw MAC/address octets as delivered by the C Worker.
    pub mac_address: Vec<u8>,
}

impl BacnetDiscoveryAddress {
    pub fn validate(&self) -> Result<(), BacnetDeviceDiscoveryError> {
        if self.network_number > 65_534
            || self.mac_address.is_empty()
            || self.mac_address.len() > 32
        {
            return Err(BacnetDeviceDiscoveryError::InvalidAddress);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetSegmentationSupport {
    SegmentedBoth,
    SegmentedTransmit,
    SegmentedReceive,
    NoSegmentation,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDiscoveredDevice {
    /// BACnet Device Object instance from I-Am.
    pub device_instance: u32,
    pub device_name: Option<String>,
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentationSupport,
    pub vendor_id: u16,
    pub address: BacnetDiscoveryAddress,
    pub object_list_size: Option<u32>,
    pub character_set_encoding: Option<u8>,
    pub services_supported: Vec<u8>,
    pub vendor_name: Option<String>,
    pub model_name: Option<String>,
    pub firmware_revision: Option<String>,
    pub application_software_version: Option<String>,
    pub duplicate: bool,
    pub accepted: bool,
}

impl BacnetDiscoveredDevice {
    pub fn validate(&self) -> Result<(), BacnetDeviceDiscoveryError> {
        if self.device_instance > BACNET_DEVICE_DISCOVERY_DEFAULT_HIGH
            || !matches!(
                self.max_apdu_length_accepted,
                50 | 128 | 206 | 480 | 1024 | 1476
            )
            || self.object_list_size.is_some_and(|size| size > 1_000_000)
            || self.services_supported.len() > 512
        {
            return Err(BacnetDeviceDiscoveryError::InvalidIAm);
        }
        self.address.validate()?;
        for value in [
            self.device_name.as_deref(),
            self.vendor_name.as_deref(),
            self.model_name.as_deref(),
            self.firmware_revision.as_deref(),
            self.application_software_version.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if value.len() > 1024 {
                return Err(BacnetDeviceDiscoveryError::InvalidText);
            }
        }
        Ok(())
    }

    /// Niagara BDiscoveryDevice.makeKey() is the device identity; network
    /// address remains a separate displayed/diagnostic field.
    pub const fn identity(&self) -> u32 {
        self.device_instance
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDeviceDiscoveryPhase {
    Collecting,
    Completed,
    Accepted,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceDiscoveryJob {
    pub job_id: String,
    pub config: BacnetDeviceDiscoveryConfig,
    pub phase: BacnetDeviceDiscoveryPhase,
    pub rows: Vec<BacnetDiscoveredDevice>,
    pub ignored_out_of_range: u64,
    pub ignored_invalid: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceAcceptance {
    pub device_instance: u32,
    pub address: BacnetDiscoveryAddress,
    pub device_name: Option<String>,
    pub vendor_id: u16,
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentationSupport,
    pub use_cov: bool,
    pub poll_interval_seconds: u32,
    pub source_discovery_job: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetDeviceDiscoveryError {
    InvalidJobId,
    InvalidConfiguration,
    InvalidNetworkFilter,
    InvalidAddress,
    InvalidIAm,
    InvalidText,
    WrongPhase,
    Capacity,
    UnknownDevice,
    DuplicateDeviceInstance,
    DeviceAlreadyConfigured,
    AddressAlreadyConfigured,
    InvalidPollInterval,
    InvalidMetadataRequest,
    DuplicateMetadataResult,
    InvalidMetadataValue,
    MetadataDeviceMismatch,
}

impl BacnetDeviceDiscoveryJob {
    pub fn new(
        job_id: impl Into<String>,
        config: BacnetDeviceDiscoveryConfig,
    ) -> Result<Self, BacnetDeviceDiscoveryError> {
        let job_id = job_id.into();
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:. ".contains(&b))
        {
            return Err(BacnetDeviceDiscoveryError::InvalidJobId);
        }
        config.validate()?;
        Ok(Self {
            job_id,
            config,
            phase: BacnetDeviceDiscoveryPhase::Collecting,
            rows: Vec::new(),
            ignored_out_of_range: 0,
            ignored_invalid: 0,
        })
    }

    /// Receive one decoded I-Am. Duplicate device identifiers are retained
    /// and both rows are flagged, matching Niagara's Learn-table behavior.
    pub fn receive_i_am(
        &mut self,
        candidate: BacnetDiscoveredDevice,
    ) -> Result<bool, BacnetDeviceDiscoveryError> {
        if self.phase != BacnetDeviceDiscoveryPhase::Collecting {
            return Err(BacnetDeviceDiscoveryError::WrongPhase);
        }
        if candidate.validate().is_err() {
            self.ignored_invalid = self.ignored_invalid.saturating_add(1);
            return Ok(false);
        }
        if !self
            .config
            .includes(candidate.device_instance, candidate.address.network_number)
        {
            self.ignored_out_of_range = self.ignored_out_of_range.saturating_add(1);
            return Ok(false);
        }
        if self.rows.len() >= BACNET_DEVICE_DISCOVERY_MAX_ROWS {
            return Err(BacnetDeviceDiscoveryError::Capacity);
        }
        let duplicate = self
            .rows
            .iter()
            .any(|row| row.identity() == candidate.identity());
        let mut candidate = candidate;
        candidate.duplicate |= duplicate;
        if duplicate {
            for row in &mut self.rows {
                if row.identity() == candidate.identity() {
                    row.duplicate = true;
                }
            }
        }
        self.rows.push(candidate);
        Ok(true)
    }

    pub fn complete(&mut self) -> Result<(), BacnetDeviceDiscoveryError> {
        if self.phase != BacnetDeviceDiscoveryPhase::Collecting {
            return Err(BacnetDeviceDiscoveryError::WrongPhase);
        }
        self.phase = BacnetDeviceDiscoveryPhase::Completed;
        Ok(())
    }

    /// Explicit Learn-table promotion. A duplicate identity or conflict with
    /// an already configured Station device is never silently accepted.
    pub fn acceptance(
        &self,
        device_instance: u32,
        configured_instances: &BTreeSet<u32>,
        configured_addresses: &BTreeSet<BacnetDiscoveryAddress>,
        use_cov: bool,
        poll_interval_seconds: u32,
    ) -> Result<BacnetDeviceAcceptance, BacnetDeviceDiscoveryError> {
        if self.phase != BacnetDeviceDiscoveryPhase::Completed {
            return Err(BacnetDeviceDiscoveryError::WrongPhase);
        }
        let row = self
            .rows
            .iter()
            .find(|row| row.device_instance == device_instance)
            .ok_or(BacnetDeviceDiscoveryError::UnknownDevice)?;
        if self
            .rows
            .iter()
            .filter(|row| row.device_instance == device_instance)
            .count()
            > 1
            || row.duplicate
        {
            return Err(BacnetDeviceDiscoveryError::DuplicateDeviceInstance);
        }
        if configured_instances.contains(&device_instance) {
            return Err(BacnetDeviceDiscoveryError::DeviceAlreadyConfigured);
        }
        if configured_addresses.contains(&row.address) {
            return Err(BacnetDeviceDiscoveryError::AddressAlreadyConfigured);
        }
        if !(1..=86_400).contains(&poll_interval_seconds) {
            return Err(BacnetDeviceDiscoveryError::InvalidPollInterval);
        }
        Ok(BacnetDeviceAcceptance {
            device_instance,
            address: row.address.clone(),
            device_name: row.device_name.clone(),
            vendor_id: row.vendor_id,
            max_apdu_length_accepted: row.max_apdu_length_accepted,
            segmentation_supported: row.segmentation_supported,
            use_cov,
            poll_interval_seconds,
            source_discovery_job: self.job_id.clone(),
        })
    }

    pub fn cancel(&mut self) -> Result<(), BacnetDeviceDiscoveryError> {
        if self.phase != BacnetDeviceDiscoveryPhase::Collecting {
            return Err(BacnetDeviceDiscoveryError::WrongPhase);
        }
        self.phase = BacnetDeviceDiscoveryPhase::Cancelled;
        self.rows.clear();
        Ok(())
    }
}

/// Niagara BBacnetDiscoverDevicesJob metadata enrichment runs after I-Am.
/// Each property is read independently: a device that rejects one optional
/// property remains discoverable and the missing field stays unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDiscoveryMetadataProperty {
    ObjectName,
    ObjectListCount,
    ProtocolServicesSupported,
    VendorName,
    ModelName,
    FirmwareRevision,
    ApplicationSoftwareVersion,
}

impl BacnetDiscoveryMetadataProperty {
    pub const fn property_id(self) -> u32 {
        match self {
            Self::ObjectName => 77,
            Self::ObjectListCount => 76,
            Self::ProtocolServicesSupported => 97,
            Self::VendorName => 121,
            Self::ModelName => 70,
            Self::FirmwareRevision => 44,
            Self::ApplicationSoftwareVersion => 12,
        }
    }

    /// Niagara reads Object_List array index zero, never the full array, just
    /// to populate the Learn table's object-count column.
    pub const fn array_index(self) -> Option<u32> {
        match self {
            Self::ObjectListCount => Some(0),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDiscoveryMetadataRead {
    pub device_instance: u32,
    pub property: BacnetDiscoveryMetadataProperty,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub timeout_ms: u32,
}

impl BacnetDiscoveryMetadataRead {
    pub fn new(
        device_instance: u32,
        property: BacnetDiscoveryMetadataProperty,
        timeout_ms: u32,
    ) -> Result<Self, BacnetDeviceDiscoveryError> {
        if device_instance > BACNET_DEVICE_DISCOVERY_DEFAULT_HIGH
            || !(100..=30_000).contains(&timeout_ms)
        {
            return Err(BacnetDeviceDiscoveryError::InvalidMetadataRequest);
        }
        Ok(Self {
            device_instance,
            property,
            property_id: property.property_id(),
            array_index: property.array_index(),
            timeout_ms,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetDiscoveryMetadataValue {
    CharacterString { text: String, encoding: u8 },
    Unsigned(u32),
    BitString { bytes: Vec<u8>, unused_bits: u8 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BacnetDiscoveryMetadataResult {
    Success { value: BacnetDiscoveryMetadataValue },
    Error { error_class: u16, error_code: u16 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceMetadataEnrichment {
    pub device_instance: u32,
    pub results:
        std::collections::BTreeMap<BacnetDiscoveryMetadataProperty, BacnetDiscoveryMetadataResult>,
}

impl BacnetDeviceMetadataEnrichment {
    pub fn new(device_instance: u32) -> Result<Self, BacnetDeviceDiscoveryError> {
        if device_instance > BACNET_DEVICE_DISCOVERY_DEFAULT_HIGH {
            return Err(BacnetDeviceDiscoveryError::InvalidIAm);
        }
        Ok(Self {
            device_instance,
            results: std::collections::BTreeMap::new(),
        })
    }

    pub fn pending_reads(
        &self,
        timeout_ms: u32,
    ) -> Result<Vec<BacnetDiscoveryMetadataRead>, BacnetDeviceDiscoveryError> {
        [
            BacnetDiscoveryMetadataProperty::ObjectName,
            BacnetDiscoveryMetadataProperty::ObjectListCount,
            BacnetDiscoveryMetadataProperty::ProtocolServicesSupported,
            BacnetDiscoveryMetadataProperty::VendorName,
            BacnetDiscoveryMetadataProperty::ModelName,
            BacnetDiscoveryMetadataProperty::FirmwareRevision,
            BacnetDiscoveryMetadataProperty::ApplicationSoftwareVersion,
        ]
        .into_iter()
        .filter(|property| !self.results.contains_key(property))
        .map(|property| {
            BacnetDiscoveryMetadataRead::new(self.device_instance, property, timeout_ms)
        })
        .collect()
    }

    pub fn record(
        &mut self,
        property: BacnetDiscoveryMetadataProperty,
        result: BacnetDiscoveryMetadataResult,
    ) -> Result<(), BacnetDeviceDiscoveryError> {
        if self.results.contains_key(&property) {
            return Err(BacnetDeviceDiscoveryError::DuplicateMetadataResult);
        }
        if let BacnetDiscoveryMetadataResult::Success { value } = &result {
            let valid = match (property, value) {
                (
                    BacnetDiscoveryMetadataProperty::ObjectName
                    | BacnetDiscoveryMetadataProperty::VendorName
                    | BacnetDiscoveryMetadataProperty::ModelName
                    | BacnetDiscoveryMetadataProperty::FirmwareRevision
                    | BacnetDiscoveryMetadataProperty::ApplicationSoftwareVersion,
                    BacnetDiscoveryMetadataValue::CharacterString { text, encoding },
                ) => text.len() <= 1024 && *encoding <= 5,
                (
                    BacnetDiscoveryMetadataProperty::ObjectListCount,
                    BacnetDiscoveryMetadataValue::Unsigned(count),
                ) => *count <= 1_000_000,
                (
                    BacnetDiscoveryMetadataProperty::ProtocolServicesSupported,
                    BacnetDiscoveryMetadataValue::BitString { bytes, unused_bits },
                ) => {
                    !bytes.is_empty()
                        && bytes.len() <= 512
                        && *unused_bits <= 7
                        && (*unused_bits == 0
                            || bytes
                                .last()
                                .is_some_and(|last| last & ((1u8 << unused_bits) - 1) == 0))
                }
                _ => false,
            };
            if !valid {
                return Err(BacnetDeviceDiscoveryError::InvalidMetadataValue);
            }
        }
        self.results.insert(property, result);
        Ok(())
    }

    /// Apply only successful metadata. BACnet errors remain explicit in the
    /// enrichment result and do not fabricate values in the Learn row.
    pub fn apply_to(
        &self,
        device: &mut BacnetDiscoveredDevice,
    ) -> Result<(), BacnetDeviceDiscoveryError> {
        if device.device_instance != self.device_instance {
            return Err(BacnetDeviceDiscoveryError::MetadataDeviceMismatch);
        }
        for (property, result) in &self.results {
            let BacnetDiscoveryMetadataResult::Success { value } = result else {
                continue;
            };
            match (property, value) {
                (
                    BacnetDiscoveryMetadataProperty::ObjectName,
                    BacnetDiscoveryMetadataValue::CharacterString { text, encoding },
                ) => {
                    // A Niagara component name is never taken verbatim from an
                    // untrusted remote device name; unsafe names remain unknown.
                    if valid_discovered_component_name(text) {
                        device.device_name = Some(text.clone());
                    }
                    device.character_set_encoding = Some(*encoding);
                }
                (
                    BacnetDiscoveryMetadataProperty::ObjectListCount,
                    BacnetDiscoveryMetadataValue::Unsigned(value),
                ) => device.object_list_size = Some(*value),
                (
                    BacnetDiscoveryMetadataProperty::ProtocolServicesSupported,
                    BacnetDiscoveryMetadataValue::BitString { bytes, .. },
                ) => device.services_supported = bytes.clone(),
                (
                    BacnetDiscoveryMetadataProperty::VendorName,
                    BacnetDiscoveryMetadataValue::CharacterString { text, .. },
                ) => device.vendor_name = Some(text.clone()),
                (
                    BacnetDiscoveryMetadataProperty::ModelName,
                    BacnetDiscoveryMetadataValue::CharacterString { text, .. },
                ) => device.model_name = Some(text.clone()),
                (
                    BacnetDiscoveryMetadataProperty::FirmwareRevision,
                    BacnetDiscoveryMetadataValue::CharacterString { text, .. },
                ) => device.firmware_revision = Some(text.clone()),
                (
                    BacnetDiscoveryMetadataProperty::ApplicationSoftwareVersion,
                    BacnetDiscoveryMetadataValue::CharacterString { text, .. },
                ) => device.application_software_version = Some(text.clone()),
                _ => return Err(BacnetDeviceDiscoveryError::InvalidMetadataValue),
            }
        }
        device.validate()
    }

    pub fn cov_supported(&self) -> Option<bool> {
        let BacnetDiscoveryMetadataResult::Success {
            value:
                BacnetDiscoveryMetadataValue::BitString {
                    bytes,
                    unused_bits: _,
                },
        } = self
            .results
            .get(&BacnetDiscoveryMetadataProperty::ProtocolServicesSupported)?
        else {
            return None;
        };
        // BACnet bit strings are MSB-first. Niagara's servicesSupported bit
        // index 5 denotes SubscribeCOV.
        Some(bytes.get(0).is_some_and(|byte| byte & (1 << 2) != 0))
    }

    pub fn is_complete(&self) -> bool {
        [
            BacnetDiscoveryMetadataProperty::ObjectName,
            BacnetDiscoveryMetadataProperty::ObjectListCount,
            BacnetDiscoveryMetadataProperty::ProtocolServicesSupported,
            BacnetDiscoveryMetadataProperty::VendorName,
            BacnetDiscoveryMetadataProperty::ModelName,
            BacnetDiscoveryMetadataProperty::FirmwareRevision,
            BacnetDiscoveryMetadataProperty::ApplicationSoftwareVersion,
        ]
        .iter()
        .all(|property| self.results.contains_key(property))
    }
}

fn valid_discovered_component_name(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 128
        && value == value.trim()
        && value
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

/// Niagara BBacnetDeviceManager Learn table projection. The row is derived
/// from the discovery job and never becomes a Station Device until the
/// separate acceptance transaction succeeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDeviceManagerColumn {
    DeviceInstance,
    DeviceName,
    Network,
    LinkLayer,
    Address,
    Vendor,
    Model,
    ObjectCount,
    MaxApdu,
    Segmentation,
    Services,
    CharacterSet,
    Duplicate,
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceManagerRow {
    pub device_instance: u32,
    pub device_name: Option<String>,
    pub network_number: u16,
    pub link_layer: BacnetDiscoveryLinkLayer,
    pub address: String,
    pub vendor_id: u16,
    pub vendor_name: Option<String>,
    pub model_name: Option<String>,
    pub object_count: Option<u32>,
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentationSupport,
    pub supported_service_count: usize,
    pub character_set_encoding: Option<u8>,
    pub duplicate: bool,
    pub accepted: bool,
    pub can_accept: bool,
    pub status: String,
}

impl BacnetDiscoveredDevice {
    /// Build the read-only Learn table row. Global Station identity/address
    /// conflicts are checked again by acceptance() at commit time.
    pub fn manager_row(&self) -> Result<BacnetDeviceManagerRow, BacnetDeviceDiscoveryError> {
        self.validate()?;
        let address = self
            .address
            .mac_address
            .iter()
            .map(|octet| format!("{octet:02X}"))
            .collect::<Vec<_>>()
            .join(":");
        let status = if self.accepted {
            "accepted"
        } else if self.duplicate {
            "duplicate_device_instance"
        } else {
            "discovered"
        };
        Ok(BacnetDeviceManagerRow {
            device_instance: self.device_instance,
            device_name: self.device_name.clone(),
            network_number: self.address.network_number,
            link_layer: self.address.link_layer,
            address,
            vendor_id: self.vendor_id,
            vendor_name: self.vendor_name.clone(),
            model_name: self.model_name.clone(),
            object_count: self.object_list_size,
            max_apdu_length_accepted: self.max_apdu_length_accepted,
            segmentation_supported: self.segmentation_supported,
            supported_service_count: self
                .services_supported
                .iter()
                .map(|byte| byte.count_ones() as usize)
                .sum(),
            character_set_encoding: self.character_set_encoding,
            duplicate: self.duplicate,
            accepted: self.accepted,
            can_accept: !self.duplicate && !self.accepted,
            status: status.to_owned(),
        })
    }
}

impl BacnetDeviceDiscoveryJob {
    /// Stable, sorted Learn-table projection. Duplicate announcements remain
    /// separate rows for operator inspection.
    pub fn manager_rows(&self) -> Result<Vec<BacnetDeviceManagerRow>, BacnetDeviceDiscoveryError> {
        let mut rows = self
            .rows
            .iter()
            .map(BacnetDiscoveredDevice::manager_row)
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by(|left, right| {
            (left.device_instance, left.network_number, &left.address).cmp(&(
                right.device_instance,
                right.network_number,
                &right.address,
            ))
        });
        Ok(rows)
    }
}
