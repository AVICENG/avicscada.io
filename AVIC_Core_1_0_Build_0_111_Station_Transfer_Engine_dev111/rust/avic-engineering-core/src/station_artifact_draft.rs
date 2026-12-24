//! Deterministic, unsigned Station Application Artifact draft.
//!
//! This is an immutable compiler output candidate. It is NOT deployable by
//! itself: a deployment service must add trusted worker manifests, validate
//! target compatibility, sign the exact payload, and run Stage/Activate fencing.

use crate::point_binding_store::FbdPointBinding;
use crate::station_model::{DriverManifest, Station};
use crate::transactional_engineering_store::CompiledStationApplication;
use crate::FbdIr;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const STATION_ARTIFACT_DRAFT_SCHEMA_VERSION: u16 = 2;
const MAX_ARTIFACT_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationArtifactDraftPayload {
    pub schema_version: u16,
    /// Monotonic target deployment generation, distinct from the source
    /// configuration transaction ID.
    pub deployment_generation: u64,
    pub source_snapshot_generation: String,
    pub project_id: String,
    pub project_revision: u64,
    pub application_id: String,
    pub application_revision: u64,
    pub station_id: String,
    pub station_revision: u64,
    pub station_document_revision: u64,
    pub binding_document_revision: u64,
    /// Canonical Niagara-style Station model captured with this exact compile.
    /// This is included in the artifact digest and deployment signature.
    pub station: Station,
    pub driver_catalog: Vec<DriverManifest>,
    pub bindings: Vec<FbdPointBinding>,
    pub fbd_ir: FbdIr,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationArtifactDraft {
    /// Content-addressed identifier: "sta-" + lowercase SHA-256 hex.
    pub artifact_id: String,
    pub payload_sha256: String,
    pub payload: StationArtifactDraftPayload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationArtifactDraftError {
    InvalidGeneration,
    InvalidSourceGeneration,
    InvalidIdentity,
    PayloadTooLarge,
    Serialization,
}

impl StationArtifactDraft {
    /// Build deterministic content-addressed output from one compiler result.
    /// The caller must allocate a monotonically increasing deployment generation.
    pub fn from_compiled_station(
        compiled: &CompiledStationApplication,
        deployment_generation: u64,
    ) -> Result<Self, StationArtifactDraftError> {
        if deployment_generation == 0 {
            return Err(StationArtifactDraftError::InvalidGeneration);
        }
        if compiled.snapshot_generation.trim().is_empty() {
            return Err(StationArtifactDraftError::InvalidSourceGeneration);
        }
        if [
            compiled.project_id.as_str(),
            compiled.application_id.as_str(),
            compiled.station_id.as_str(),
        ]
        .iter()
        .any(|value| value.trim().is_empty())
            || compiled.project_revision == 0
            || compiled.application_revision == 0
            || compiled.station_revision == 0
            || compiled.station_document_revision == 0
        {
            return Err(StationArtifactDraftError::InvalidIdentity);
        }

        let mut bindings = compiled.bindings.clone();
        bindings.sort_by(|left, right| {
            (
                &left.block_id,
                &left.port_id,
                &left.point_id,
                &left.binding_id,
            )
                .cmp(&(
                    &right.block_id,
                    &right.port_id,
                    &right.point_id,
                    &right.binding_id,
                ))
        });
        let payload = StationArtifactDraftPayload {
            schema_version: STATION_ARTIFACT_DRAFT_SCHEMA_VERSION,
            deployment_generation,
            source_snapshot_generation: compiled.snapshot_generation.clone(),
            project_id: compiled.project_id.clone(),
            project_revision: compiled.project_revision,
            application_id: compiled.application_id.clone(),
            application_revision: compiled.application_revision,
            station_id: compiled.station_id.clone(),
            station_revision: compiled.station_revision,
            station_document_revision: compiled.station_document_revision,
            binding_document_revision: compiled.binding_document_revision,
            station: compiled.station.clone(),
            driver_catalog: compiled.driver_catalog.clone(),
            bindings,
            fbd_ir: compiled.ir.clone(),
        };
        let bytes =
            serde_json::to_vec(&payload).map_err(|_| StationArtifactDraftError::Serialization)?;
        if bytes.is_empty() || bytes.len() > MAX_ARTIFACT_PAYLOAD_BYTES {
            return Err(StationArtifactDraftError::PayloadTooLarge);
        }
        let digest = Sha256::digest(&bytes);
        let payload_sha256 = hex_lower(&digest);
        let artifact_id = format!("sta-{payload_sha256}");
        Ok(Self {
            artifact_id,
            payload_sha256,
            payload,
        })
    }

    /// Recompute the digest before the next trusted packaging/signing boundary.
    pub fn verify_digest(&self) -> Result<bool, StationArtifactDraftError> {
        let bytes = serde_json::to_vec(&self.payload)
            .map_err(|_| StationArtifactDraftError::Serialization)?;
        if bytes.is_empty() || bytes.len() > MAX_ARTIFACT_PAYLOAD_BYTES {
            return Err(StationArtifactDraftError::PayloadTooLarge);
        }
        let digest = hex_lower(&Sha256::digest(&bytes));
        Ok(self.payload_sha256 == digest && self.artifact_id == format!("sta-{digest}"))
    }

    pub fn payload_bytes(&self) -> Result<Vec<u8>, StationArtifactDraftError> {
        let bytes = serde_json::to_vec(&self.payload)
            .map_err(|_| StationArtifactDraftError::Serialization)?;
        if bytes.is_empty() || bytes.len() > MAX_ARTIFACT_PAYLOAD_BYTES {
            return Err(StationArtifactDraftError::PayloadTooLarge);
        }
        Ok(bytes)
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transactional_engineering_store::CompiledStationApplication;

    fn compiled() -> CompiledStationApplication {
        CompiledStationApplication {
            snapshot_generation: "cfg-17".into(),
            project_id: "project-a".into(),
            project_revision: 3,
            application_id: "app-a".into(),
            application_revision: 5,
            station_id: "station-a".into(),
            station_revision: 7,
            station_document_revision: 9,
            binding_document_revision: 11,
            station: Station {
                id: "station-a".into(),
                name: "Station A".into(),
                revision: 7,
                networks: vec![],
                points: vec![],
                interlocks: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
            },
            driver_catalog: vec![],
            bindings: vec![FbdPointBinding {
                binding_id: "binding-a".into(),
                point_id: "ahu.sat".into(),
                point_revision: 4,
                block_id: "supply-temp".into(),
                port_id: "IN".into(),
            }],
            ir: FbdIr {
                schema_version: 1,
                compiler_version: 1,
                blocks: vec![],
                connections: vec![],
                combinational_order: vec![],
                stateful_blocks: vec![],
            },
        }
    }

    #[test]
    fn artifact_draft_is_content_addressed_and_verifiable() {
        let draft = StationArtifactDraft::from_compiled_station(&compiled(), 12).unwrap();
        assert!(draft.verify_digest().unwrap());
        assert_eq!(draft.artifact_id, format!("sta-{}", draft.payload_sha256));
        let decoded: StationArtifactDraftPayload =
            serde_json::from_slice(&draft.payload_bytes().unwrap()).unwrap();
        assert_eq!(decoded.deployment_generation, 12);
        assert_eq!(decoded.source_snapshot_generation, "cfg-17");
        assert_eq!(decoded.bindings[0].point_id, "ahu.sat");
        assert_eq!(decoded.station.id, "station-a");
        assert!(decoded.driver_catalog.is_empty());
    }

    #[test]
    fn signed_artifact_payload_preserves_bacnet_writable_point_contract() {
        use crate::station_model::{
            BacnetProxyExt, Point, PointAccess, PointDirection, PointOwner, PointValueType,
            QualitySemantics, ScalarType, UnitDimension,
        };

        let mut source = compiled();
        source.station.points.push(Point {
            id: "ahu.supply_fan.enable".into(),
            name: "Supply Fan Enable".into(),
            revision: 4,
            value_type: PointValueType {
                scalar: ScalarType::Bool,
                dimension: UnitDimension::Dimensionless,
                unit_code: "none".into(),
            },
            direction: PointDirection::Bidirectional,
            access: PointAccess::ReadWrite,
            owner: PointOwner::Physical {
                network_id: "bacnet-network".into(),
                driver_id: "bacnet-driver".into(),
                device_id: "ahu-1".into(),
                source_binding: "bacnet://device/1001/object/4:1/property/85".into(),
            },
            quality_semantics: QualitySemantics::ReportedBySource,
            bacnet_proxy: Some(BacnetProxyExt {
                device_instance: 1001,
                object_type: 4,
                object_instance: 1,
                property_id: 85,
                array_index: None,
                write_priority: 16,
            }),
        });

        let draft = StationArtifactDraft::from_compiled_station(&source, 12).unwrap();
        let decoded: StationArtifactDraftPayload =
            serde_json::from_slice(&draft.payload_bytes().unwrap()).unwrap();
        let point = decoded
            .station
            .points
            .iter()
            .find(|point| point.id == "ahu.supply_fan.enable")
            .unwrap();
        assert_eq!(point.access, PointAccess::ReadWrite);
        assert_eq!(point.direction, PointDirection::Bidirectional);
        assert_eq!(point.value_type.scalar, ScalarType::Bool);
        assert_eq!(
            point.bacnet_proxy,
            Some(BacnetProxyExt {
                device_instance: 1001,
                object_type: 4,
                object_instance: 1,
                property_id: 85,
                array_index: None,
                write_priority: 16,
            })
        );
        assert!(draft.verify_digest().unwrap());
    }

    #[test]
    fn artifact_identity_changes_with_deployment_generation() {
        let first = StationArtifactDraft::from_compiled_station(&compiled(), 12).unwrap();
        let second = StationArtifactDraft::from_compiled_station(&compiled(), 13).unwrap();
        assert_ne!(first.artifact_id, second.artifact_id);
    }

    #[test]
    fn artifact_rejects_zero_generation() {
        assert_eq!(
            StationArtifactDraft::from_compiled_station(&compiled(), 0).unwrap_err(),
            StationArtifactDraftError::InvalidGeneration
        );
    }

    #[test]
    fn artifact_digest_detects_payload_mutation() {
        let mut draft = StationArtifactDraft::from_compiled_station(&compiled(), 12).unwrap();
        draft.payload.station.name.push_str(" changed");
        assert!(!draft.verify_digest().unwrap());
    }
}
