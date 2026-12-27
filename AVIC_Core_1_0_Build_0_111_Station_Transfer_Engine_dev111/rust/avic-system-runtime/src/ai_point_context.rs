//! Bounded, read-only live Point context for the AVIC engineering assistant.
//!
//! This module joins an immutable verified Station point catalog with one
//! owner-consistent Runtime snapshot. It does not issue commands, infer
//! equipment relationships, or block FBD execution.

use crate::point_class_registry::{
    StationCatalogPointBinding, StationPointCatalogIdentity, VerifiedStationPointCatalog,
};
use crate::station_control_service::{StationPointSnapshotBatch, StationRuntimeControlClient};
use crate::station_runtime::{PointValue, StationRuntimeState};
use std::collections::BTreeSet;
use std::time::Duration;

pub const MAX_AI_POINT_CONTEXT_PAGE: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub struct AiStationPoint {
    pub binding: StationCatalogPointBinding,
    /// None means the Runtime had no value, or was not Running at snapshot time.
    pub value: Option<PointValue>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AiStationPointContext {
    pub station: StationPointCatalogIdentity,
    /// Runtime generation is deliberately separate from immutable Artifact generation.
    pub runtime_generation: u64,
    pub runtime_state: StationRuntimeState,
    pub points: Vec<AiStationPoint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiPointContextError {
    InvalidRequest,
    UnknownPoint(String),
    SnapshotStationMismatch,
    SnapshotShapeMismatch,
    SnapshotSourceMismatch(String),
    SnapshotGenerationMismatch(String),
    RuntimeSnapshot(String),
}

/// Read only explicitly selected Points through the bounded Station Runtime
/// owner queue. No Worker endpoint or mutable Runtime state is exposed.
pub fn build_live_station_point_context(
    catalog: &VerifiedStationPointCatalog,
    runtime: &StationRuntimeControlClient,
    point_ids: Vec<String>,
    timeout: Duration,
) -> Result<AiStationPointContext, AiPointContextError> {
    if timeout.is_zero() {
        return Err(AiPointContextError::InvalidRequest);
    }
    let snapshot = runtime
        .point_snapshot_page(point_ids.clone(), timeout)
        .map_err(|error| AiPointContextError::RuntimeSnapshot(format!("{error:?}")))?;
    build_station_point_context_from_snapshot(catalog, &snapshot, &point_ids)
}

/// Pure assembler kept separate from I/O so all identity and data-integrity
/// rules can be tested without a live Worker or Station process.
pub fn build_station_point_context_from_snapshot(
    catalog: &VerifiedStationPointCatalog,
    snapshot: &StationPointSnapshotBatch,
    point_ids: &[String],
) -> Result<AiStationPointContext, AiPointContextError> {
    if point_ids.is_empty() || point_ids.len() > MAX_AI_POINT_CONTEXT_PAGE {
        return Err(AiPointContextError::InvalidRequest);
    }
    let mut unique = BTreeSet::new();
    for point_id in point_ids {
        if point_id.trim().is_empty() || !unique.insert(point_id.as_str()) {
            return Err(AiPointContextError::InvalidRequest);
        }
        if catalog.point_binding(point_id).is_none() {
            return Err(AiPointContextError::UnknownPoint(point_id.clone()));
        }
    }

    if snapshot.station_id != catalog.identity().station_id {
        return Err(AiPointContextError::SnapshotStationMismatch);
    }
    if snapshot.points.len() != point_ids.len() {
        return Err(AiPointContextError::SnapshotShapeMismatch);
    }

    let mut points = Vec::with_capacity(point_ids.len());
    for (requested_id, entry) in point_ids.iter().zip(snapshot.points.iter()) {
        if entry.point_id != *requested_id {
            return Err(AiPointContextError::SnapshotShapeMismatch);
        }
        let binding = catalog
            .point_binding(requested_id)
            .ok_or_else(|| AiPointContextError::UnknownPoint(requested_id.clone()))?
            .clone();

        let value = match entry.value.as_ref() {
            Some(value) => {
                if value.source_id != binding.source_id {
                    return Err(AiPointContextError::SnapshotSourceMismatch(
                        requested_id.clone(),
                    ));
                }
                if value.generation != snapshot.generation {
                    return Err(AiPointContextError::SnapshotGenerationMismatch(
                        requested_id.clone(),
                    ));
                }
                if snapshot.runtime_state == StationRuntimeState::Running {
                    Some(value.clone())
                } else {
                    // A stopped/faulted Runtime's retained value is not presented
                    // as live telemetry to the model.
                    None
                }
            }
            None => None,
        };
        points.push(AiStationPoint { binding, value });
    }

    Ok(AiStationPointContext {
        station: catalog.identity().clone(),
        runtime_generation: snapshot.generation,
        runtime_state: snapshot.runtime_state,
        points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point_class_registry::{
        ManifestPointClassBinding, PointClassRegistry, StationManifestPointClassCatalog,
        VerifiedStationPointCatalog,
    };
    use crate::point_freshness::{PointClassDescriptor, PointSamplingPolicy, SequenceSemantics};
    use crate::station_control_service::PointSnapshotEntry;
    use crate::station_runtime::PointQuality;
    use serde_json::json;

    fn catalog() -> VerifiedStationPointCatalog {
        let descriptor = PointClassDescriptor {
            class_id: "avic:periodic-analog".into(),
            class_version: "1.0.0".into(),
            sequence_semantics: SequenceSemantics::MonotonicOnly,
            sampling: PointSamplingPolicy::Periodic {
                expected_interval_ns: 1_000,
                allowed_jitter_ns: 100,
                missed_intervals: 2,
                max_retry_budget_ns: 100,
                at_risk_window_ns: 300,
                emits_every_interval: false,
            },
        };
        let registry = PointClassRegistry::load_after_manifest_verification(
            StationManifestPointClassCatalog {
                generation: 7,
                classes: vec![descriptor],
                bindings: vec![ManifestPointClassBinding {
                    point_id: "ahu.supply.temp".into(),
                    source_id: "worker:bacnet-1".into(),
                    class_id: "avic:periodic-analog".into(),
                    class_version: "1.0.0".into(),
                }],
            },
        )
        .unwrap();
        VerifiedStationPointCatalog::from_verified_worker_registries(vec![(
            crate::host_control::VerifiedStationArtifactIdentity {
                installation_id: "install-a".into(),
                project_id: "project-a".into(),
                station_id: "station-a".into(),
                driver_instance_id: "bacnet-1".into(),
                artifact_id: "manifest-bacnet".into(),
                generation: 7,
            },
            registry,
        )])
        .unwrap()
    }

    fn sample(generation: u64, source_id: &str) -> PointValue {
        PointValue {
            value: json!(22.5),
            quality: PointQuality::Good,
            source_timestamp_ns: Some(1_000),
            receive_timestamp_ns: 1_100,
            server_timestamp_ns: 1_200,
            source_id: source_id.into(),
            generation,
            sequence: 9,
            status_flags: 0,
            schema_version: 1,
        }
    }

    fn snapshot(
        station_id: &str,
        generation: u64,
        runtime_state: StationRuntimeState,
        value: Option<PointValue>,
    ) -> StationPointSnapshotBatch {
        StationPointSnapshotBatch {
            station_id: station_id.into(),
            generation,
            runtime_state,
            deployment_identity: None,
            points: vec![PointSnapshotEntry {
                point_id: "ahu.supply.temp".into(),
                value,
                last_write_value: None,
            }],
        }
    }

    #[test]
    fn context_joins_verified_binding_to_owner_snapshot_without_conflating_generations() {
        let result = build_station_point_context_from_snapshot(
            &catalog(),
            &snapshot(
                "station-a",
                41,
                StationRuntimeState::Running,
                Some(sample(41, "worker:bacnet-1")),
            ),
            &["ahu.supply.temp".into()],
        )
        .unwrap();
        assert_eq!(result.station.generation, 7);
        assert_eq!(result.runtime_generation, 41);
        assert_eq!(result.points[0].binding.artifact_id, "manifest-bacnet");
        assert_eq!(result.points[0].value.as_ref().unwrap().value, json!(22.5));
    }

    #[test]
    fn context_rejects_wrong_station_source_and_runtime_generation() {
        let ids = vec!["ahu.supply.temp".into()];
        assert_eq!(
            build_station_point_context_from_snapshot(
                &catalog(),
                &snapshot("station-other", 41, StationRuntimeState::Running, None),
                &ids
            )
            .unwrap_err(),
            AiPointContextError::SnapshotStationMismatch
        );
        assert_eq!(
            build_station_point_context_from_snapshot(
                &catalog(),
                &snapshot(
                    "station-a",
                    41,
                    StationRuntimeState::Running,
                    Some(sample(41, "worker:other"))
                ),
                &ids
            )
            .unwrap_err(),
            AiPointContextError::SnapshotSourceMismatch("ahu.supply.temp".into())
        );
        assert_eq!(
            build_station_point_context_from_snapshot(
                &catalog(),
                &snapshot(
                    "station-a",
                    41,
                    StationRuntimeState::Running,
                    Some(sample(40, "worker:bacnet-1"))
                ),
                &ids
            )
            .unwrap_err(),
            AiPointContextError::SnapshotGenerationMismatch("ahu.supply.temp".into())
        );
    }

    #[test]
    fn context_rejects_unbound_duplicate_and_oversized_selection() {
        assert!(matches!(
            build_station_point_context_from_snapshot(
                &catalog(),
                &snapshot("station-a", 41, StationRuntimeState::Running, None),
                &["unknown".into()]
            ),
            Err(AiPointContextError::UnknownPoint(_))
        ));
        let duplicate = vec!["ahu.supply.temp".into(), "ahu.supply.temp".into()];
        assert_eq!(
            build_station_point_context_from_snapshot(
                &catalog(),
                &snapshot("station-a", 41, StationRuntimeState::Running, None),
                &duplicate
            )
            .unwrap_err(),
            AiPointContextError::InvalidRequest
        );
        let oversized = vec!["ahu.supply.temp".to_owned(); MAX_AI_POINT_CONTEXT_PAGE + 1];
        assert_eq!(
            build_station_point_context_from_snapshot(
                &catalog(),
                &snapshot("station-a", 41, StationRuntimeState::Running, None),
                &oversized
            )
            .unwrap_err(),
            AiPointContextError::InvalidRequest
        );
    }

    #[test]
    fn stopped_runtime_never_exposes_retained_value_as_live() {
        let result = build_station_point_context_from_snapshot(
            &catalog(),
            &snapshot(
                "station-a",
                41,
                StationRuntimeState::Stopped,
                Some(sample(41, "worker:bacnet-1")),
            ),
            &["ahu.supply.temp".into()],
        )
        .unwrap();
        assert!(result.points[0].value.is_none());
    }
}
