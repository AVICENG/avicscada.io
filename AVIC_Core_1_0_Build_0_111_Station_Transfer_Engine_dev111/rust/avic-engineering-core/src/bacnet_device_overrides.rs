//! Niagara bacnetUtil device override components ported to Rust.
//!
//! Source classes: BDeviceOverride, BApduSizeOverride, BSegmentationOverride,
//! BServiceOverride, BServicesSupportedOverride and BRpmOverride.
//! Rust computes effective capabilities. A configured override can restrict
//! a peer, but can never advertise functionality absent from the C Worker.
use serde::{Deserialize, Serialize};

pub const BACNET_SERVICE_BITS: usize = 40;
// BACnet Confirmed-Request service choice 14 is ReadPropertyMultiple;
// choice 16 is WritePropertyMultiple and must not drive the read scheduler.
pub const BACNET_SERVICE_READ_PROPERTY_MULTIPLE: usize = 14;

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
        match (
            peer_can_transmit && worker_can_receive,
            peer_can_receive && worker_can_transmit,
        ) {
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
    /// Services Supported bits indexed by BACnet service choice (wire order is MSB-first).
    pub services_supported: Vec<bool>,
    pub revision: u64,
}

impl BacnetDeviceCapabilitySnapshot {
    /// Decode the BACnet Services_Supported bit-string payload. BACnet bit 0
    /// occupies the most-significant bit of the first octet (unlike Rust's
    /// native integer bit numbering). The declared bit count is preserved.
    pub fn services_from_bacnet_bitstring(
        octets: &[u8],
        bit_count: usize,
    ) -> Result<Vec<bool>, BacnetDeviceOverrideError> {
        if bit_count > BACNET_SERVICE_BITS || octets.len() != bit_count.div_ceil(8) {
            return Err(BacnetDeviceOverrideError::InvalidServiceBitString);
        }
        if bit_count % 8 != 0 && !octets.is_empty() {
            let unused_mask = (1u8 << (8 - (bit_count % 8))) - 1;
            if octets[octets.len() - 1] & unused_mask != 0 {
                return Err(BacnetDeviceOverrideError::InvalidServiceBitString);
            }
        }
        Ok((0..bit_count)
            .map(|index| octets[index / 8] & (0x80 >> (index % 8)) != 0)
            .collect())
    }

    /// Encode service-choice indexed capabilities into BACnet's MSB-first
    /// bit-string representation. Missing trailing service choices are false.
    pub fn services_to_bacnet_bitstring(
        services: &[bool],
    ) -> Result<[u8; BACNET_SERVICE_BITS / 8], BacnetDeviceOverrideError> {
        if services.len() > BACNET_SERVICE_BITS {
            return Err(BacnetDeviceOverrideError::InvalidServiceBitString);
        }
        let mut octets = [0u8; BACNET_SERVICE_BITS / 8];
        for (index, supported) in services.iter().copied().enumerate() {
            if supported {
                octets[index / 8] |= 0x80 >> (index % 8);
            }
        }
        Ok(octets)
    }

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
            || self
                .max_apdu_length_accepted
                .is_some_and(|size| !valid_apdu_size(size))
            || self
                .protocol_services_supported
                .as_ref()
                .is_some_and(|bits| bits.len() > BACNET_SERVICE_BITS)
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
            self.max_apdu_length_accepted
                .unwrap_or(device.max_apdu_length_accepted)
        } else {
            device.max_apdu_length_accepted
        };
        let max_apdu_length_accepted = requested_apdu.min(worker.max_apdu_length_accepted);

        let requested_segmentation = if self.enabled {
            self.segmentation_supported
                .unwrap_or(device.segmentation_supported)
        } else {
            device.segmentation_supported
        };
        let segmentation_supported =
            requested_segmentation.intersect(worker.segmentation_supported);

        let base_services = if self.enabled {
            self.protocol_services_supported
                .as_ref()
                .unwrap_or(&device.services_supported)
        } else {
            &device.services_supported
        };
        let max_bits = base_services.len().max(worker.services_supported.len());
        let mut services_supported = Vec::with_capacity(max_bits);
        for index in 0..max_bits {
            let requested = base_services.get(index).copied().unwrap_or(false);
            let executable = worker
                .services_supported
                .get(index)
                .copied()
                .unwrap_or(false);
            services_supported.push(requested && executable);
        }

        if self.enabled {
            if let Some(use_rpm) = self.use_rpm {
                if services_supported.len() <= BACNET_SERVICE_READ_PROPERTY_MULTIPLE {
                    services_supported.resize(BACNET_SERVICE_READ_PROPERTY_MULTIPLE + 1, false);
                }
                services_supported[BACNET_SERVICE_READ_PROPERTY_MULTIPLE] &= use_rpm
                    && worker
                        .services_supported
                        .get(BACNET_SERVICE_READ_PROPERTY_MULTIPLE)
                        .copied()
                        .unwrap_or(false);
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

    /// Apply a Niagara Workbench override edit with compare-and-swap revision
    /// fencing. Nested Options distinguish leave-unchanged from clear.
    pub fn apply_patch(
        &mut self,
        expected_revision: u64,
        patch: BacnetDeviceOverridePatch,
    ) -> Result<u64, BacnetDeviceOverrideError> {
        if self.revision != expected_revision {
            return Err(BacnetDeviceOverrideError::StaleRevision);
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetDeviceOverrideError::RevisionExhausted)?;
        let mut candidate = self.clone();
        if let Some(value) = patch.enabled {
            candidate.enabled = value;
        }
        if let Some(value) = patch.max_apdu_length_accepted {
            candidate.max_apdu_length_accepted = value;
        }
        if let Some(value) = patch.segmentation_supported {
            candidate.segmentation_supported = value;
        }
        if let Some(value) = patch.protocol_services_supported {
            candidate.protocol_services_supported = value;
        }
        if let Some(value) = patch.use_rpm {
            candidate.use_rpm = value;
        }
        candidate.revision = next_revision;
        candidate.validate()?;
        *self = candidate;
        Ok(self.revision)
    }

    /// Niagara BServicesSupportedOverride.reset(): restore the Device Object's
    /// configured service bit-string; if no Device Object exists, clear all.
    /// Revision overflow is checked before any field is changed.
    pub fn reset_services_from_device(
        &mut self,
        device_services: Option<Vec<bool>>,
    ) -> Result<(), BacnetDeviceOverrideError> {
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetDeviceOverrideError::RevisionExhausted)?;
        if device_services
            .as_ref()
            .is_some_and(|bits| bits.len() > BACNET_SERVICE_BITS)
        {
            return Err(BacnetDeviceOverrideError::InvalidOverride);
        }
        // Niagara's NO_SERVICES_SUPPORTED constant is a 40-bit all-false
        // BACnet Services_Supported value, not a zero-length bit string.
        self.protocol_services_supported =
            Some(device_services.unwrap_or_else(|| vec![false; BACNET_SERVICE_BITS]));
        self.revision = next_revision;
        Ok(())
    }
}

/// Partial edit payload for the Niagara Device Override property sheet.
/// Some(None) clears an optional override; None preserves it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceOverridePatch {
    pub enabled: Option<bool>,
    pub max_apdu_length_accepted: Option<Option<u16>>,
    pub segmentation_supported: Option<Option<BacnetSegmentation>>,
    pub protocol_services_supported: Option<Option<Vec<bool>>>,
    pub use_rpm: Option<Option<bool>>,
}

/// Niagara BBacnetDevice keeps an ordered list of DeviceOverride children.
/// APDU overrides combine by minimum, segmentation uses the first matching
/// override, and ServiceOverride children transform the current bit string
/// sequentially in component-start order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceOverrideChain {
    pub revision: u64,
    pub entries: Vec<BacnetDeviceOverrideEntry>,
}

impl Default for BacnetDeviceOverrideChain {
    fn default() -> Self {
        Self {
            revision: 1,
            entries: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceOverrideEntry {
    pub id: String,
    pub kind: BacnetDeviceOverrideKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetDeviceOverrideKind {
    ApduSize(u16),
    Segmentation(BacnetSegmentation),
    ServicesSupported(Vec<bool>),
    UseRpm(bool),
}

impl BacnetDeviceOverrideChain {
    pub fn validate(&self) -> Result<(), BacnetDeviceOverrideError> {
        if self.revision == 0 || self.entries.len() > 256 {
            return Err(BacnetDeviceOverrideError::InvalidOverride);
        }
        let mut ids = std::collections::BTreeSet::new();
        for entry in &self.entries {
            if entry.id.is_empty()
                || entry.id.len() > 128
                || !entry
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
                || !ids.insert(entry.id.as_str())
            {
                return Err(BacnetDeviceOverrideError::InvalidOverride);
            }
            match &entry.kind {
                BacnetDeviceOverrideKind::ApduSize(size) if !valid_apdu_size(*size) => {
                    return Err(BacnetDeviceOverrideError::InvalidOverride);
                }
                BacnetDeviceOverrideKind::ServicesSupported(bits)
                    if bits.len() > BACNET_SERVICE_BITS =>
                {
                    return Err(BacnetDeviceOverrideError::InvalidOverride);
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn replace(
        &mut self,
        expected_revision: u64,
        entries: Vec<BacnetDeviceOverrideEntry>,
    ) -> Result<u64, BacnetDeviceOverrideError> {
        if self.revision != expected_revision {
            return Err(BacnetDeviceOverrideError::StaleRevision);
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(BacnetDeviceOverrideError::RevisionExhausted)?;
        let candidate = Self { revision, entries };
        candidate.validate()?;
        *self = candidate;
        Ok(revision)
    }

    /// Apply the same ordered extension semantics as BBacnetDevice:
    /// every APDU override lowers the current ceiling, the first segmentation
    /// override wins, and service masks/RPM toggles compose in list order.
    /// The Worker capability intersection is applied last as AVIC's safety cap.
    pub fn effective(
        &self,
        device: &BacnetDeviceCapabilitySnapshot,
        worker: &BacnetDeviceCapabilitySnapshot,
    ) -> Result<BacnetEffectiveDeviceCapabilities, BacnetDeviceOverrideError> {
        self.validate()?;
        device.validate()?;
        worker.validate()?;

        let mut apdu = device.max_apdu_length_accepted;
        let mut segmentation = None;
        let mut services = device.services_supported.clone();
        for entry in &self.entries {
            match &entry.kind {
                BacnetDeviceOverrideKind::ApduSize(size) => apdu = apdu.min(*size),
                BacnetDeviceOverrideKind::Segmentation(value) => {
                    if segmentation.is_none() {
                        segmentation = Some(*value);
                    }
                }
                BacnetDeviceOverrideKind::ServicesSupported(bits) => {
                    services = bits.clone();
                }
                BacnetDeviceOverrideKind::UseRpm(enabled) => {
                    if services.len() <= BACNET_SERVICE_READ_PROPERTY_MULTIPLE {
                        services.resize(BACNET_SERVICE_READ_PROPERTY_MULTIPLE + 1, false);
                    }
                    services[BACNET_SERVICE_READ_PROPERTY_MULTIPLE] = *enabled;
                }
            }
        }
        let max_bits = services.len().max(worker.services_supported.len());
        let services_supported = (0..max_bits)
            .map(|index| {
                services.get(index).copied().unwrap_or(false)
                    && worker
                        .services_supported
                        .get(index)
                        .copied()
                        .unwrap_or(false)
            })
            .collect();
        Ok(BacnetEffectiveDeviceCapabilities {
            max_apdu_length_accepted: apdu.min(worker.max_apdu_length_accepted),
            segmentation_supported: segmentation
                .unwrap_or(device.segmentation_supported)
                .intersect(worker.segmentation_supported),
            services_supported,
            source_device_revision: device.revision,
            source_worker_revision: worker.revision,
            override_revision: self.revision,
        })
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
    InvalidServiceBitString,
    StaleRevision,
    RevisionExhausted,
    InvalidRuntimeIdentity,
    StaleGeneration,
    StaleCapabilityRevision,
    InconsistentEffectiveCapabilities,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_supported_uses_bacnet_msb_first_bit_order() {
        let services = vec![true, false, true, false, false, false, false, true, true];
        let wire = BacnetDeviceCapabilitySnapshot::services_to_bacnet_bitstring(&services).unwrap();
        assert_eq!(wire[0], 0xA1);
        assert_eq!(wire[1], 0x80);
        let decoded =
            BacnetDeviceCapabilitySnapshot::services_from_bacnet_bitstring(&wire[..2], 9).unwrap();
        assert_eq!(decoded, services);
    }

    #[test]
    fn services_supported_rejects_nonzero_unused_bits_and_wrong_length() {
        assert_eq!(
            BacnetDeviceCapabilitySnapshot::services_from_bacnet_bitstring(&[0x80, 0x01], 9),
            Err(BacnetDeviceOverrideError::InvalidServiceBitString)
        );
        assert_eq!(
            BacnetDeviceCapabilitySnapshot::services_from_bacnet_bitstring(&[0x80], 9),
            Err(BacnetDeviceOverrideError::InvalidServiceBitString)
        );
    }

    #[test]
    fn patch_is_revision_fenced_and_can_clear_overrides() {
        let mut config = BacnetDeviceOverrideConfig {
            max_apdu_length_accepted: Some(480),
            use_rpm: Some(false),
            enabled: true,
            revision: 4,
            ..Default::default()
        };
        let patch = BacnetDeviceOverridePatch {
            max_apdu_length_accepted: Some(None),
            use_rpm: Some(None),
            ..Default::default()
        };
        assert_eq!(
            config.apply_patch(3, patch.clone()),
            Err(BacnetDeviceOverrideError::StaleRevision)
        );
        assert_eq!(config.max_apdu_length_accepted, Some(480));
        assert_eq!(config.apply_patch(4, patch), Ok(5));
        assert_eq!(config.max_apdu_length_accepted, None);
        assert_eq!(config.use_rpm, None);
    }

    #[test]
    fn invalid_patch_does_not_partially_mutate_config() {
        let mut config = BacnetDeviceOverrideConfig {
            enabled: false,
            revision: 1,
            ..Default::default()
        };
        let before = config.clone();
        let patch = BacnetDeviceOverridePatch {
            enabled: Some(true),
            max_apdu_length_accepted: Some(Some(999)),
            ..Default::default()
        };
        assert_eq!(
            config.apply_patch(1, patch),
            Err(BacnetDeviceOverrideError::InvalidOverride)
        );
        assert_eq!(config, before);
    }

    #[test]
    fn reset_without_device_object_restores_niagara_forty_bit_empty_service_mask() {
        let mut config = BacnetDeviceOverrideConfig {
            protocol_services_supported: Some(vec![true, true]),
            enabled: true,
            revision: 4,
            ..Default::default()
        };
        config.reset_services_from_device(None).unwrap();
        assert_eq!(config.revision, 5);
        assert_eq!(
            config.protocol_services_supported,
            Some(vec![false; BACNET_SERVICE_BITS])
        );
        let encoded = BacnetDeviceCapabilitySnapshot::services_to_bacnet_bitstring(
            config.protocol_services_supported.as_deref().unwrap(),
        )
        .unwrap();
        assert_eq!(encoded, [0u8; BACNET_SERVICE_BITS / 8]);
    }

    #[test]
    fn reset_checks_overflow_before_mutating_any_field() {
        let mut config = BacnetDeviceOverrideConfig {
            protocol_services_supported: Some(vec![true]),
            revision: u64::MAX,
            ..Default::default()
        };
        let before = config.clone();
        assert_eq!(
            config.reset_services_from_device(None),
            Err(BacnetDeviceOverrideError::RevisionExhausted)
        );
        assert_eq!(config, before);
    }

    fn capability(revision: u64, rpm: bool, apdu: u16) -> BacnetDeviceCapabilitySnapshot {
        let mut services_supported = vec![false; BACNET_SERVICE_READ_PROPERTY_MULTIPLE + 1];
        services_supported[BACNET_SERVICE_READ_PROPERTY_MULTIPLE] = rpm;
        BacnetDeviceCapabilitySnapshot {
            max_apdu_length_accepted: apdu,
            segmentation_supported: BacnetSegmentation::SegmentedBoth,
            services_supported,
            revision,
        }
    }

    #[test]
    fn ordered_niagara_overrides_apply_min_first_and_service_transformations_in_order() {
        let device = capability(1, true, 1476);
        let worker = capability(1, true, 1024);
        let mut chain = BacnetDeviceOverrideChain::default();
        chain
            .replace(
                1,
                vec![
                    BacnetDeviceOverrideEntry {
                        id: "apdu-a".into(),
                        kind: BacnetDeviceOverrideKind::ApduSize(1024),
                    },
                    BacnetDeviceOverrideEntry {
                        id: "apdu-b".into(),
                        kind: BacnetDeviceOverrideKind::ApduSize(480),
                    },
                    BacnetDeviceOverrideEntry {
                        id: "rpm-off".into(),
                        kind: BacnetDeviceOverrideKind::UseRpm(false),
                    },
                    BacnetDeviceOverrideEntry {
                        id: "services".into(),
                        kind: BacnetDeviceOverrideKind::ServicesSupported(vec![
                            true;
                            BACNET_SERVICE_BITS
                        ]),
                    },
                ],
            )
            .unwrap();
        let effective = chain.effective(&device, &worker).unwrap();
        assert_eq!(effective.max_apdu_length_accepted, 480);
        // Later BServicesSupportedOverride replaces the earlier RPM toggle.
        assert!(effective.supports_rpm());

        chain
            .replace(
                2,
                vec![
                    BacnetDeviceOverrideEntry {
                        id: "services".into(),
                        kind: BacnetDeviceOverrideKind::ServicesSupported(vec![
                            true;
                            BACNET_SERVICE_BITS
                        ]),
                    },
                    BacnetDeviceOverrideEntry {
                        id: "rpm-off".into(),
                        kind: BacnetDeviceOverrideKind::UseRpm(false),
                    },
                ],
            )
            .unwrap();
        assert!(!chain.effective(&device, &worker).unwrap().supports_rpm());
    }

    #[test]
    fn ordered_segmentation_override_uses_first_child_and_worker_intersection() {
        let device = capability(1, true, 1476);
        let mut worker = capability(1, true, 1024);
        worker.segmentation_supported = BacnetSegmentation::SegmentedReceive;
        let chain = BacnetDeviceOverrideChain {
            revision: 1,
            entries: vec![
                BacnetDeviceOverrideEntry {
                    id: "first".into(),
                    kind: BacnetDeviceOverrideKind::Segmentation(BacnetSegmentation::SegmentedBoth),
                },
                BacnetDeviceOverrideEntry {
                    id: "second".into(),
                    kind: BacnetDeviceOverrideKind::Segmentation(
                        BacnetSegmentation::NoSegmentation,
                    ),
                },
            ],
        };
        let effective = chain.effective(&device, &worker).unwrap();
        assert_eq!(
            effective.segmentation_supported,
            BacnetSegmentation::SegmentedTransmit
        );
    }

    #[test]
    fn ordered_override_replace_is_revision_fenced_and_atomic() {
        let mut chain = BacnetDeviceOverrideChain::default();
        let before = chain.clone();
        assert_eq!(
            chain.replace(0, vec![]),
            Err(BacnetDeviceOverrideError::StaleRevision)
        );
        assert_eq!(chain, before);
        assert_eq!(
            chain.replace(
                1,
                vec![
                    BacnetDeviceOverrideEntry {
                        id: "same".into(),
                        kind: BacnetDeviceOverrideKind::ApduSize(480),
                    },
                    BacnetDeviceOverrideEntry {
                        id: "same".into(),
                        kind: BacnetDeviceOverrideKind::ApduSize(206),
                    },
                ]
            ),
            Err(BacnetDeviceOverrideError::InvalidOverride)
        );
        assert_eq!(chain, before);
    }

    #[test]
    fn tuning_runtime_uses_worker_ceiling_and_selects_rpm_only_when_effective() {
        let runtime = BacnetDeviceTuningRuntime::new(
            "device-1".into(),
            9,
            capability(1, true, 1476),
            capability(1, false, 480),
            BacnetDeviceOverrideConfig {
                enabled: true,
                revision: 1,
                use_rpm: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(runtime.max_apdu_length_accepted(), 480);
        assert_eq!(runtime.read_strategy(), BacnetReadStrategy::ReadProperty);
        assert!(runtime.validate_snapshot(9).is_ok());
    }

    #[test]
    fn tuning_patch_is_generation_and_revision_fenced_and_atomic() {
        let mut runtime = BacnetDeviceTuningRuntime::new(
            "device-1".into(),
            9,
            capability(1, true, 1476),
            capability(1, true, 1024),
            BacnetDeviceOverrideConfig {
                enabled: true,
                revision: 2,
                ..Default::default()
            },
        )
        .unwrap();
        let before = runtime.clone();
        let patch = BacnetDeviceOverridePatch {
            use_rpm: Some(Some(false)),
            ..Default::default()
        };
        assert_eq!(
            runtime.apply_override_patch(8, 2, patch.clone()),
            Err(BacnetDeviceOverrideError::StaleGeneration)
        );
        assert_eq!(runtime, before);
        assert_eq!(
            runtime.apply_override_patch(9, 1, patch.clone()),
            Err(BacnetDeviceOverrideError::StaleRevision)
        );
        assert_eq!(runtime, before);
        assert_eq!(runtime.apply_override_patch(9, 2, patch), Ok(3));
        assert_eq!(runtime.read_strategy(), BacnetReadStrategy::ReadProperty);
    }

    #[test]
    fn niagara_rpm_rejects_downgrade_only_the_affected_device() {
        use crate::bacnet_manager_contract::{NiagaraRpmRecovery, NiagaraRpmReject};
        let make_runtime = || {
            BacnetDeviceTuningRuntime::new(
                "device-1".into(),
                9,
                capability(1, true, 480),
                capability(1, true, 480),
                BacnetDeviceOverrideConfig {
                    enabled: true,
                    revision: 1,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let mut unsupported = make_runtime();
        assert_eq!(
            unsupported.apply_rpm_reject(NiagaraRpmReject::UnrecognizedService),
            NiagaraRpmRecovery::UseReadPropertyFallback
        );
        assert_eq!(
            unsupported.read_strategy(),
            BacnetReadStrategy::ReadProperty
        );

        let mut overflow = make_runtime();
        assert_eq!(
            overflow.apply_rpm_reject(NiagaraRpmReject::BufferOverflow),
            NiagaraRpmRecovery::ReduceApduAndRetry
        );
        assert_eq!(overflow.max_apdu_length_accepted(), 475);
        assert_eq!(
            overflow.read_strategy(),
            BacnetReadStrategy::ReadPropertyMultiple
        );
        assert_eq!(
            overflow.apply_rpm_reject(NiagaraRpmReject::Other(7)),
            NiagaraRpmRecovery::NoAutomaticFallback
        );
        assert_eq!(overflow.max_apdu_length_accepted(), 475);
    }

    #[test]
    fn raw_bacnet_reject_reason_drives_niagara_per_device_recovery() {
        use crate::bacnet_manager_contract::NiagaraRpmRecovery;
        let mut runtime = BacnetDeviceTuningRuntime::new(
            "device-1".into(),
            9,
            capability(1, true, 480),
            capability(1, true, 480),
            BacnetDeviceOverrideConfig {
                enabled: true,
                revision: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            runtime.apply_bacnet_reject_reason(1),
            NiagaraRpmRecovery::ReduceApduAndRetry
        );
        assert_eq!(runtime.max_apdu_length_accepted(), 475);
        assert_eq!(
            runtime.apply_bacnet_reject_reason(9),
            NiagaraRpmRecovery::UseReadPropertyFallback
        );
        assert_eq!(runtime.read_strategy(), BacnetReadStrategy::ReadProperty);
        assert_eq!(
            runtime.apply_bacnet_reject_reason(7),
            NiagaraRpmRecovery::NoAutomaticFallback
        );
    }

    #[test]
    fn tuning_refresh_rejects_stale_discovery_and_tampered_snapshot() {
        let mut runtime = BacnetDeviceTuningRuntime::new(
            "device-1".into(),
            9,
            capability(2, true, 1024),
            capability(3, true, 1024),
            BacnetDeviceOverrideConfig {
                enabled: true,
                revision: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let before = runtime.clone();
        assert_eq!(
            runtime.refresh_capabilities(9, capability(2, false, 480), capability(3, true, 1024)),
            Err(BacnetDeviceOverrideError::StaleCapabilityRevision)
        );
        assert_eq!(runtime, before);
        runtime.effective.max_apdu_length_accepted = 1476;
        assert_eq!(
            runtime.validate_snapshot(9),
            Err(BacnetDeviceOverrideError::InconsistentEffectiveCapabilities)
        );
    }
}

/// Station-owned runtime aggregate for Niagara Device Tuning. It binds the
/// Device Object's observed capabilities, the actual Worker capability ceiling
/// and the Workbench override property group into one generation-fenced view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetDeviceTuningRuntime {
    pub device_id: String,
    pub generation: u64,
    pub device_capabilities: BacnetDeviceCapabilitySnapshot,
    pub worker_capabilities: BacnetDeviceCapabilitySnapshot,
    pub overrides: BacnetDeviceOverrideConfig,
    /// Optional ordered Niagara DeviceOverride child list. When non-empty,
    /// this takes precedence over the legacy single-property override record.
    #[serde(default)]
    pub ordered_overrides: BacnetDeviceOverrideChain,
    pub effective: BacnetEffectiveDeviceCapabilities,
    /// Dynamic per-device downgrade learned from real BACnet RPM Reject APDUs.
    #[serde(default)]
    pub rpm_disabled_after_reject: bool,
    /// Reduced per-device APDU ceiling after a BufferOverflow Reject.
    #[serde(default)]
    pub max_apdu_after_reject: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetReadStrategy {
    ReadProperty,
    ReadPropertyMultiple,
}

impl BacnetDeviceTuningRuntime {
    pub fn new(
        device_id: String,
        generation: u64,
        device_capabilities: BacnetDeviceCapabilitySnapshot,
        worker_capabilities: BacnetDeviceCapabilitySnapshot,
        overrides: BacnetDeviceOverrideConfig,
    ) -> Result<Self, BacnetDeviceOverrideError> {
        if device_id.is_empty() || device_id.len() > 128 || generation == 0 {
            return Err(BacnetDeviceOverrideError::InvalidRuntimeIdentity);
        }
        let effective = overrides.effective(&device_capabilities, &worker_capabilities)?;
        Ok(Self {
            device_id,
            generation,
            device_capabilities,
            worker_capabilities,
            overrides,
            ordered_overrides: BacnetDeviceOverrideChain::default(),
            effective,
            rpm_disabled_after_reject: false,
            max_apdu_after_reject: None,
        })
    }

    fn recompute_effective(
        &self,
        overrides: &BacnetDeviceOverrideConfig,
        ordered: &BacnetDeviceOverrideChain,
        device: &BacnetDeviceCapabilitySnapshot,
        worker: &BacnetDeviceCapabilitySnapshot,
    ) -> Result<BacnetEffectiveDeviceCapabilities, BacnetDeviceOverrideError> {
        ordered.validate()?;
        if ordered.entries.is_empty() {
            overrides.effective(device, worker)
        } else {
            ordered.effective(device, worker)
        }
    }

    /// Atomically replace Niagara's ordered DeviceOverride children. The
    /// exact list order is significant for service overrides; a stale edit
    /// cannot reorder or partially mutate the active chain.
    pub fn replace_ordered_overrides(
        &mut self,
        generation: u64,
        expected_revision: u64,
        entries: Vec<BacnetDeviceOverrideEntry>,
    ) -> Result<u64, BacnetDeviceOverrideError> {
        if generation != self.generation {
            return Err(BacnetDeviceOverrideError::StaleGeneration);
        }
        let mut candidate = self.ordered_overrides.clone();
        let revision = candidate.replace(expected_revision, entries)?;
        let effective = self.recompute_effective(
            &self.overrides,
            &candidate,
            &self.device_capabilities,
            &self.worker_capabilities,
        )?;
        self.ordered_overrides = candidate;
        self.effective = effective;
        Ok(revision)
    }

    /// Recompute before committing an override edit. A rejected or stale
    /// Workbench edit leaves both the stored config and effective view intact.
    pub fn apply_override_patch(
        &mut self,
        generation: u64,
        expected_revision: u64,
        patch: BacnetDeviceOverridePatch,
    ) -> Result<u64, BacnetDeviceOverrideError> {
        if generation != self.generation {
            return Err(BacnetDeviceOverrideError::StaleGeneration);
        }
        let mut candidate = self.overrides.clone();
        let revision = candidate.apply_patch(expected_revision, patch)?;
        let effective = self.recompute_effective(
            &candidate,
            &self.ordered_overrides,
            &self.device_capabilities,
            &self.worker_capabilities,
        )?;
        self.overrides = candidate;
        self.effective = effective;
        Ok(revision)
    }

    /// Refresh observations only when both source revisions advance or remain
    /// current. Stale discovery responses cannot overwrite newer capabilities.
    pub fn refresh_capabilities(
        &mut self,
        generation: u64,
        device: BacnetDeviceCapabilitySnapshot,
        worker: BacnetDeviceCapabilitySnapshot,
    ) -> Result<(), BacnetDeviceOverrideError> {
        if generation != self.generation {
            return Err(BacnetDeviceOverrideError::StaleGeneration);
        }
        if device.revision <= self.device_capabilities.revision
            || worker.revision < self.worker_capabilities.revision
            || (worker.revision == self.worker_capabilities.revision
                && worker != self.worker_capabilities)
        {
            return Err(BacnetDeviceOverrideError::StaleCapabilityRevision);
        }
        let effective =
            self.recompute_effective(&self.overrides, &self.ordered_overrides, &device, &worker)?;
        self.device_capabilities = device;
        self.worker_capabilities = worker;
        self.effective = effective;
        Ok(())
    }

    pub fn read_strategy(&self) -> BacnetReadStrategy {
        if !self.rpm_disabled_after_reject && self.effective.supports_rpm() {
            BacnetReadStrategy::ReadPropertyMultiple
        } else {
            BacnetReadStrategy::ReadProperty
        }
    }

    pub fn max_apdu_length_accepted(&self) -> u16 {
        self.max_apdu_after_reject
            .unwrap_or(self.effective.max_apdu_length_accepted)
            .min(self.effective.max_apdu_length_accepted)
    }

    /// Apply Niagara's per-device BBacnetDevice.poll() reject downgrade.
    /// Reject reason 9 disables RPM for this peer; reason 1 reduces the APDU
    /// ceiling by five octets and retries with a smaller request until the
    /// ceiling reaches the fallback threshold. Other Reject reasons are not
    /// silently reinterpreted.
    /// Apply a Reject-PDU reason received from the BACnet transport. This
    /// is the Station-side entry point for the raw reason octet decoded by the
    /// worker; the per-device tuning state remains the sole downgrade owner.
    pub fn apply_bacnet_reject_reason(
        &mut self,
        reason: u8,
    ) -> crate::bacnet_manager_contract::NiagaraRpmRecovery {
        self.apply_rpm_reject(
            crate::bacnet_manager_contract::NiagaraRpmReject::from_bacnet_reason(reason),
        )
    }

    pub fn apply_rpm_reject(
        &mut self,
        reject: crate::bacnet_manager_contract::NiagaraRpmReject,
    ) -> crate::bacnet_manager_contract::NiagaraRpmRecovery {
        use crate::bacnet_manager_contract::{NiagaraRpmRecovery, NiagaraRpmReject};
        match reject {
            NiagaraRpmReject::UnrecognizedService => {
                self.rpm_disabled_after_reject = true;
                NiagaraRpmRecovery::UseReadPropertyFallback
            }
            NiagaraRpmReject::BufferOverflow => {
                let reduced = self.max_apdu_length_accepted().saturating_sub(5);
                self.max_apdu_after_reject = Some(reduced);
                if reduced <= 50 {
                    self.rpm_disabled_after_reject = true;
                    NiagaraRpmRecovery::UseReadPropertyFallback
                } else {
                    NiagaraRpmRecovery::ReduceApduAndRetry
                }
            }
            NiagaraRpmReject::Other(_) => NiagaraRpmRecovery::NoAutomaticFallback,
        }
    }

    /// Validate persisted Station state and reject a tampered/stale derived
    /// capability view rather than trusting serialized effective values.
    pub fn validate_snapshot(
        &self,
        expected_generation: u64,
    ) -> Result<(), BacnetDeviceOverrideError> {
        if self.device_id.is_empty()
            || self.device_id.len() > 128
            || self.generation == 0
            || self.generation != expected_generation
        {
            return Err(BacnetDeviceOverrideError::InvalidRuntimeIdentity);
        }
        let effective = self.recompute_effective(
            &self.overrides,
            &self.ordered_overrides,
            &self.device_capabilities,
            &self.worker_capabilities,
        )?;
        if effective != self.effective
            || self
                .max_apdu_after_reject
                .is_some_and(|limit| limit > self.effective.max_apdu_length_accepted)
            || (self.rpm_disabled_after_reject
                && self.read_strategy() != BacnetReadStrategy::ReadProperty)
        {
            return Err(BacnetDeviceOverrideError::InconsistentEffectiveCapabilities);
        }
        Ok(())
    }
}
