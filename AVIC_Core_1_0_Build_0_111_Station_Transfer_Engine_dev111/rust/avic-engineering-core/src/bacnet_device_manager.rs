//! Niagara BACnet Device Manager engineering record and revision-fenced edits.
//!
//! Ports the editable Device Manager columns separately from the read-only
//! Learn projection. Station owns configuration and revision checks; device
//! telemetry/metadata remain observations and are never fabricated by edits.
use crate::bacnet_device_discovery::{BacnetDiscoveryAddress, BacnetSegmentationSupport};
use serde::{Deserialize, Serialize};

pub const BACNET_DEVICE_MANAGER_MAX_COV_SUBSCRIPTIONS: u16 = 4_096;
pub const BACNET_DEVICE_MANAGER_MAX_EXTENSIONS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDeviceManagerColumn {
    Name,
    Extensions,
    DeviceId,
    Status,
    NetworkNumber,
    MacAddress,
    MaxApdu,
    Segmentation,
    VendorName,
    ModelName,
    FirmwareRevision,
    ApplicationSoftwareVersion,
    CharacterSet,
    Enabled,
    Health,
    UseCov,
    MaxCovSubscriptions,
    CurrentCovSubscriptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDeviceHealth {
    Unknown,
    Healthy,
    Degraded,
    Fault,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceManagerRecord {
    pub schema_version: u16,
    pub revision: u64,
    pub device_instance: u32,
    pub name: String,
    pub extensions: Vec<String>,
    pub address: BacnetDiscoveryAddress,
    pub enabled: bool,
    pub use_cov: bool,
    pub max_cov_subscriptions: u16,
    /// Runtime count is an observation, not a configurable reservation.
    pub current_cov_subscriptions: u16,
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentationSupport,
    pub vendor_id: u16,
    pub vendor_name: Option<String>,
    pub model_name: Option<String>,
    pub firmware_revision: Option<String>,
    pub application_software_version: Option<String>,
    pub character_set_encoding: Option<u8>,
    pub health: BacnetDeviceHealth,
    pub status: String,
}

/// Typed projection of the complete Niagara Device Manager row. It keeps
/// link-layer bytes and optional device metadata typed so the HTML table does
/// not have to infer BACnet identity from formatted display strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceManagerRow {
    pub name: String,
    pub extensions: Vec<String>,
    pub device_id: u32,
    pub status: String,
    pub network_number: u16,
    pub link_layer: crate::bacnet_device_discovery::BacnetDiscoveryLinkLayer,
    pub mac_address: Vec<u8>,
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentationSupport,
    pub vendor_name: Option<String>,
    pub model_name: Option<String>,
    pub firmware_revision: Option<String>,
    pub application_software_version: Option<String>,
    pub character_set_encoding: Option<u8>,
    pub enabled: bool,
    pub health: BacnetDeviceHealth,
    pub use_cov: bool,
    pub max_cov_subscriptions: u16,
    pub current_cov_subscriptions: u16,
}

impl BacnetDeviceManagerRecord {
    /// Create the Station-side manager row only from an explicitly accepted
    /// Learn candidate. The caller supplies the final safe component name;
    /// discovery metadata is copied as observed and missing values stay None.
    pub fn from_accepted_discovery(
        device: &crate::bacnet_device_discovery::BacnetDiscoveredDevice,
        name: String,
    ) -> Result<Self, BacnetDeviceManagerError> {
        device
            .validate()
            .map_err(|_| BacnetDeviceManagerError::InvalidRecord)?;
        if !device.accepted {
            return Err(BacnetDeviceManagerError::DeviceNotAccepted);
        }
        let record = Self {
            schema_version: 1,
            revision: 1,
            device_instance: device.device_instance,
            name,
            extensions: Vec::new(),
            address: device.address.clone(),
            enabled: true,
            // Niagara's Use COV is an operator-controlled setting, not an
            // automatic side effect of discovering COV capability.
            use_cov: false,
            max_cov_subscriptions: 0,
            current_cov_subscriptions: 0,
            max_apdu_length_accepted: device.max_apdu_length_accepted,
            segmentation_supported: device.segmentation_supported,
            vendor_id: device.vendor_id,
            vendor_name: device.vendor_name.clone(),
            model_name: device.model_name.clone(),
            firmware_revision: device.firmware_revision.clone(),
            application_software_version: device.application_software_version.clone(),
            character_set_encoding: device.character_set_encoding,
            health: BacnetDeviceHealth::Unknown,
            status: "discovered".to_owned(),
        };
        record.validate()?;
        Ok(record)
    }

    /// Project all 18 Niagara Device Manager columns from the validated
    /// Station record. No missing vendor metadata is replaced with guesses.
    pub fn row(&self) -> Result<BacnetDeviceManagerRow, BacnetDeviceManagerError> {
        self.validate()?;
        Ok(BacnetDeviceManagerRow {
            name: self.name.clone(),
            extensions: self.extensions.clone(),
            device_id: self.device_instance,
            status: self.status.clone(),
            network_number: self.address.network_number,
            link_layer: self.address.link_layer,
            mac_address: self.address.mac_address.clone(),
            max_apdu_length_accepted: self.max_apdu_length_accepted,
            segmentation_supported: self.segmentation_supported,
            vendor_name: self.vendor_name.clone(),
            model_name: self.model_name.clone(),
            firmware_revision: self.firmware_revision.clone(),
            application_software_version: self.application_software_version.clone(),
            character_set_encoding: self.character_set_encoding,
            enabled: self.enabled,
            health: self.health,
            use_cov: self.use_cov,
            max_cov_subscriptions: self.max_cov_subscriptions,
            current_cov_subscriptions: self.current_cov_subscriptions,
        })
    }

    /// Exact Niagara Device Manager column inventory. Hidden columns remain
    /// represented so UI visibility never changes the engineering schema.
    pub const fn columns() -> &'static [BacnetDeviceManagerColumn] {
        use BacnetDeviceManagerColumn::*;
        &[
            Name,
            Extensions,
            DeviceId,
            Status,
            NetworkNumber,
            MacAddress,
            MaxApdu,
            Segmentation,
            VendorName,
            ModelName,
            FirmwareRevision,
            ApplicationSoftwareVersion,
            CharacterSet,
            Enabled,
            Health,
            UseCov,
            MaxCovSubscriptions,
            CurrentCovSubscriptions,
        ]
    }

    pub fn validate(&self) -> Result<(), BacnetDeviceManagerError> {
        if self.schema_version != 1
            || self.revision == 0
            || self.device_instance > 4_194_302
            || self.name.trim().is_empty()
            || self.name.len() > 255
            || self.name.chars().any(char::is_control)
            || self.extensions.len() > BACNET_DEVICE_MANAGER_MAX_EXTENSIONS
            || self
                .extensions
                .iter()
                .any(|v| v.trim().is_empty() || v.len() > 512)
            || self.max_cov_subscriptions > BACNET_DEVICE_MANAGER_MAX_COV_SUBSCRIPTIONS
            || self.current_cov_subscriptions > BACNET_DEVICE_MANAGER_MAX_COV_SUBSCRIPTIONS
            || !(50..=1_476).contains(&self.max_apdu_length_accepted)
            || self.status.len() > 128
            || self.status.chars().any(char::is_control)
        {
            return Err(BacnetDeviceManagerError::InvalidRecord);
        }
        self.address
            .validate()
            .map_err(|_| BacnetDeviceManagerError::InvalidAddress)?;
        if !self.use_cov && self.max_cov_subscriptions != 0 {
            return Err(BacnetDeviceManagerError::CovConfigurationMismatch);
        }
        if self.use_cov && self.max_cov_subscriptions == 0 {
            return Err(BacnetDeviceManagerError::CovConfigurationMismatch);
        }
        if self.vendor_name.as_ref().is_some_and(|v| v.len() > 255)
            || self.model_name.as_ref().is_some_and(|v| v.len() > 255)
            || self
                .firmware_revision
                .as_ref()
                .is_some_and(|v| v.len() > 255)
            || self
                .application_software_version
                .as_ref()
                .is_some_and(|v| v.len() > 255)
            || self.character_set_encoding.is_some_and(|v| v > 5)
        {
            return Err(BacnetDeviceManagerError::InvalidMetadata);
        }
        Ok(())
    }

    /// Apply a Niagara Device Manager edit against the exact row revision.
    /// Candidate validation precedes replacement, so a rejected edit is atomic.
    pub fn apply_patch(
        &mut self,
        expected_revision: u64,
        patch: BacnetDeviceManagerPatch,
    ) -> Result<u64, BacnetDeviceManagerError> {
        self.validate()?;
        if expected_revision != self.revision {
            return Err(BacnetDeviceManagerError::StaleRevision);
        }
        let mut candidate = self.clone();
        if let Some(name) = patch.name {
            candidate.name = name;
        }
        if let Some(address) = patch.address {
            candidate.address = address;
        }
        if let Some(enabled) = patch.enabled {
            candidate.enabled = enabled;
        }
        if let Some(use_cov) = patch.use_cov {
            candidate.use_cov = use_cov;
        }
        if let Some(max_cov_subscriptions) = patch.max_cov_subscriptions {
            candidate.max_cov_subscriptions = max_cov_subscriptions;
        }
        if let Some(max_apdu_length_accepted) = patch.max_apdu_length_accepted {
            candidate.max_apdu_length_accepted = max_apdu_length_accepted;
        }
        if let Some(segmentation_supported) = patch.segmentation_supported {
            candidate.segmentation_supported = segmentation_supported;
        }
        candidate.revision = candidate
            .revision
            .checked_add(1)
            .ok_or(BacnetDeviceManagerError::RevisionExhausted)?;
        candidate.validate()?;
        let next_revision = candidate.revision;
        *self = candidate;
        Ok(next_revision)
    }

    /// Runtime COV count is updated independently of engineering edits.
    /// Stale worker generations must be rejected by the caller before this
    /// observation is applied to the current Station record.
    pub fn record_cov_subscription_count(
        &mut self,
        active: u16,
    ) -> Result<(), BacnetDeviceManagerError> {
        if active > BACNET_DEVICE_MANAGER_MAX_COV_SUBSCRIPTIONS
            || active > self.max_cov_subscriptions
            || (!self.use_cov && active != 0)
        {
            return Err(BacnetDeviceManagerError::InvalidCovCount);
        }
        self.current_cov_subscriptions = active;
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceManagerPatch {
    pub name: Option<String>,
    pub address: Option<BacnetDiscoveryAddress>,
    pub enabled: Option<bool>,
    pub use_cov: Option<bool>,
    pub max_cov_subscriptions: Option<u16>,
    pub max_apdu_length_accepted: Option<u16>,
    pub segmentation_supported: Option<BacnetSegmentationSupport>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDeviceManagerError {
    DeviceNotAccepted,
    InvalidRecord,
    InvalidAddress,
    InvalidMetadata,
    CovConfigurationMismatch,
    InvalidCovCount,
    StaleRevision,
    RevisionExhausted,
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_device_discovery::BacnetDiscoveryLinkLayer;

    fn record() -> BacnetDeviceManagerRecord {
        BacnetDeviceManagerRecord {
            schema_version: 1,
            revision: 3,
            device_instance: 1200,
            name: "AHU_1".into(),
            extensions: vec!["BacnetDeviceExt".into()],
            address: BacnetDiscoveryAddress {
                network_number: 42,
                link_layer: BacnetDiscoveryLinkLayer::Mstp,
                mac_address: vec![7],
            },
            enabled: true,
            use_cov: true,
            max_cov_subscriptions: 32,
            current_cov_subscriptions: 4,
            max_apdu_length_accepted: 480,
            segmentation_supported: BacnetSegmentationSupport::SegmentedBoth,
            vendor_id: 7,
            vendor_name: Some("Vendor".into()),
            model_name: Some("Model".into()),
            firmware_revision: None,
            application_software_version: Some("1.2".into()),
            character_set_encoding: Some(0),
            health: BacnetDeviceHealth::Healthy,
            status: "online".into(),
        }
    }

    #[test]
    fn device_manager_row_projects_all_eighteen_columns_without_fabricating_metadata() {
        let row = record().row().unwrap();
        assert_eq!(BacnetDeviceManagerRecord::columns().len(), 18);
        assert_eq!(row.device_id, 1200);
        assert_eq!(row.network_number, 42);
        assert_eq!(row.link_layer, BacnetDiscoveryLinkLayer::Mstp);
        assert_eq!(row.mac_address, vec![7]);
        assert_eq!(row.current_cov_subscriptions, 4);
        assert_eq!(row.vendor_name.as_deref(), Some("Vendor"));
        assert_eq!(row.firmware_revision, None);
    }

    #[test]
    fn device_manager_row_rejects_invalid_record_before_projection() {
        let mut invalid = record();
        invalid.current_cov_subscriptions = invalid.max_cov_subscriptions + 1;
        assert_eq!(
            invalid.row(),
            Err(BacnetDeviceManagerError::InvalidRecord)
        );
    }

    #[test]
    fn cov_runtime_observation_does_not_change_engineering_revision() {
        let mut value = record();
        let revision = value.revision;
        value.record_cov_subscription_count(12).unwrap();
        assert_eq!(value.current_cov_subscriptions, 12);
        assert_eq!(value.revision, revision);
        assert_eq!(
            value.record_cov_subscription_count(33),
            Err(BacnetDeviceManagerError::InvalidCovCount)
        );
        assert_eq!(value.current_cov_subscriptions, 12);
    }
}
