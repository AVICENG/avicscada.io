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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
        if self.network_number > 65_534 || self.mac_address.is_empty() || self.mac_address.len() > 32 {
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
            || !matches!(self.max_apdu_length_accepted, 50 | 128 | 206 | 480 | 1024 | 1476)
            || self.vendor_id > 4_095
            || self.object_list_size.is_some_and(|size| size > 1_000_000)
            || self.character_set_encoding.is_some_and(|encoding| encoding > 255)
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
        ].into_iter().flatten() {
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
}

impl BacnetDeviceDiscoveryJob {
    pub fn new(
        job_id: impl Into<String>,
        config: BacnetDeviceDiscoveryConfig,
    ) -> Result<Self, BacnetDeviceDiscoveryError> {
        let job_id = job_id.into();
        if job_id.is_empty() || job_id.len() > 128
            || !job_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:. ".contains(&b))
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
        if !self.config.includes(candidate.device_instance, candidate.address.network_number) {
            self.ignored_out_of_range = self.ignored_out_of_range.saturating_add(1);
            return Ok(false);
        }
        if self.rows.len() >= BACNET_DEVICE_DISCOVERY_MAX_ROWS {
            return Err(BacnetDeviceDiscoveryError::Capacity);
        }
        let duplicate = self.rows.iter().any(|row| row.identity() == candidate.identity());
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
        let row = self.rows.iter().find(|row| row.device_instance == device_instance)
            .ok_or(BacnetDeviceDiscoveryError::UnknownDevice)?;
        if self.rows.iter().filter(|row| row.device_instance == device_instance).count() > 1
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
