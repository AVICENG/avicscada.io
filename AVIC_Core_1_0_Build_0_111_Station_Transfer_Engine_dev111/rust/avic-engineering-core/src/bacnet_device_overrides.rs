//! Niagara bacnetUtil device override components ported to Rust.
//!
//! Source classes: BDeviceOverride, BApduSizeOverride, BSegmentationOverride,
//! BServiceOverride, BServicesSupportedOverride and BRpmOverride.
//! Rust computes effective capabilities. A configured override can restrict
//! a peer, but can never advertise functionality absent from the C Worker.
use serde::{Deserialize, Serialize};

pub const BACNET_SERVICE_BITS: usize = 40;
pub const BACNET_SERVICE_READ_PROPERTY_MULTIPLE: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetSegmentation {
    NoSegmentation,
    SegmentedTransmit,
    SegmentedReceive,
    SegmentedBoth,
}

impl BacnetSegmentation {
    /// Restrict a peer's advertised segmentation to what this Worker can
    /// actually execute. A no-segmentation side always wins.
    pub fn intersect(self, worker: Self) -> Self {
        use BacnetSegmentation::*;
        let peer_can_transmit = matches!(self, SegmentedTransmit | SegmentedBoth);
        let peer_can_receive = matches!(self, SegmentedReceive | SegmentedBoth);
        let worker_can_receive = matches!(worker, SegmentedReceive | SegmentedBoth);
        let worker_can_transmit = matches!(worker, SegmentedTransmit | SegmentedBoth);
        match (peer_can_transmit && worker_can_receive, peer_can_receive && worker_can_transmit) {
            (true, true) => SegmentedBoth,
            (true, false) => SegmentedTransmit,
            (false, true) => SegmentedReceive,
            (false, false) => NoSegmentation,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceCapabilitySnapshot {
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentation,
    /// Services Supported bit-string, least-significant service index first.
    pub services_supported: Vec<bool>,
    pub revision: u64,
}

impl BacnetDeviceCapabilitySnapshot {
    pub fn validate(&self) -> Result<(), BacnetDeviceOverrideError> {
        if !valid_apdu_size(self.max_apdu_length_accepted)
            || self.services_supported.len() > BACNET_SERVICE_BITS
            || self.revision == 0
        {
            return Err(BacnetDeviceOverrideError::InvalidCapabilitySnapshot);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceOverrideConfig {
    pub max_apdu_length_accepted: Option<u16>,
    pub segmentation_supported: Option<BacnetSegmentation>,
    /// Full replacement mask, subsequently intersected with Worker support.
    pub protocol_services_supported: Option<Vec<bool>>,
    /// Niagara BRpmOverride's explicit useRPM toggle.
    pub use_rpm: Option<bool>,
    pub enabled: bool,
    pub revision: u64,
}

impl BacnetDeviceOverrideConfig {
    pub fn validate(&self) -> Result<(), BacnetDeviceOverrideError> {
        if self.revision == 0
            || self.max_apdu_length_accepted.is_some_and(|size| !valid_apdu_size(size))
            || self.protocol_services_supported.as_ref().is_some_and(|bits| bits.len() > BACNET_SERVICE_BITS)
        {
            return Err(BacnetDeviceOverrideError::InvalidOverride);
        }
        Ok(())
    }

    /// Apply the Niagara override chain to remote device capabilities.
    /// Device-reported values are the base; explicit override values replace
    /// them, then Worker capability intersection prevents false advertisement.
    pub fn effective(
        &self,
        device: &BacnetDeviceCapabilitySnapshot,
        worker: &BacnetDeviceCapabilitySnapshot,
    ) -> Result<BacnetEffectiveDeviceCapabilities, BacnetDeviceOverrideError> {
        self.validate()?;
        device.validate()?;
        worker.validate()?;

        let requested_apdu = if self.enabled {
            self.max_apdu_length_accepted.unwrap_or(device.max_apdu_length_accepted)
        } else {
            device.max_apdu_length_accepted
        };
        let max_apdu_length_accepted = requested_apdu.min(worker.max_apdu_length_accepted);

        let requested_segmentation = if self.enabled {
            self.segmentation_supported.unwrap_or(device.segmentation_supported)
        } else {
            device.segmentation_supported
        };
        let segmentation_supported = requested_segmentation.intersect(worker.segmentation_supported);

        let base_services = if self.enabled {
            self.protocol_services_supported.as_ref().unwrap_or(&device.services_supported)
        } else {
            &device.services_supported
        };
        let max_bits = base_services.len().max(worker.services_supported.len());
        let mut services_supported = Vec::with_capacity(max_bits);
        for index in 0..max_bits {
            let requested = base_services.get(index).copied().unwrap_or(false);
            let executable = worker.services_supported.get(index).copied().unwrap_or(false);
            services_supported.push(requested && executable);
        }

        if self.enabled {
            if let Some(use_rpm) = self.use_rpm {
                if services_supported.len() <= BACNET_SERVICE_READ_PROPERTY_MULTIPLE {
                    services_supported.resize(BACNET_SERVICE_READ_PROPERTY_MULTIPLE + 1, false);
                }
                services_supported[BACNET_SERVICE_READ_PROPERTY_MULTIPLE] &=
                    use_rpm && worker.services_supported.get(BACNET_SERVICE_READ_PROPERTY_MULTIPLE).copied().unwrap_or(false);
            }
        }

        Ok(BacnetEffectiveDeviceCapabilities {
            max_apdu_length_accepted,
            segmentation_supported,
            services_supported,
            source_device_revision: device.revision,
            source_worker_revision: worker.revision,
            override_revision: self.revision,
        })
    }

    /// Niagara BServicesSupportedOverride.reset(): restore the Device Object's
    /// configured service bit-string; if no Device Object exists, clear all.
    pub fn reset_services_from_device(&mut self, device_services: Option<Vec<bool>>) -> Result<(), BacnetDeviceOverrideError> {
        self.protocol_services_supported = Some(device_services.unwrap_or_default());
        self.revision = self.revision.checked_add(1).ok_or(BacnetDeviceOverrideError::RevisionExhausted)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEffectiveDeviceCapabilities {
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentation,
    pub services_supported: Vec<bool>,
    pub source_device_revision: u64,
    pub source_worker_revision: u64,
    pub override_revision: u64,
}

impl BacnetEffectiveDeviceCapabilities {
    pub fn supports_service(&self, index: usize) -> bool {
        self.services_supported.get(index).copied().unwrap_or(false)
    }

    pub fn supports_rpm(&self) -> bool {
        self.supports_service(BACNET_SERVICE_READ_PROPERTY_MULTIPLE)
    }
}

fn valid_apdu_size(value: u16) -> bool {
    matches!(value, 50 | 128 | 206 | 480 | 1024 | 1476)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetDeviceOverrideError {
    InvalidCapabilitySnapshot,
    InvalidOverride,
    RevisionExhausted,
}
