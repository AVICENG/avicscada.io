//! Per-Worker session generation and replay/ordering guard for Data Plane frames.

use crate::worker_contract::WorkerFrameHeader;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequenceGap {
    pub first_missing: u64,
    pub last_missing: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequenceAcceptance {
    pub gap: Option<SequenceGap>,
    /// Exact retry of the most recently accepted telemetry or application RPC frame.
    /// The caller must replay its response without applying the operation twice.
    pub duplicate: bool,
}

/// Bounded, generation-scoped counters for accepted Worker telemetry frames.
/// These diagnostics are in-memory only; they are not a durable loss journal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkerSequenceDiagnostics {
    pub generation: u64,
    pub accepted_frames: u64,
    pub frame_gap_events: u64,
    pub missing_frames: u64,
    pub last_accepted_sequence: u64,
    pub last_gap: Option<SequenceGap>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerSessionError {
    InvalidWorkerId,
    InvalidGeneration,
    WorkerIdentityMismatch { expected: String, actual: String },
    StaleGeneration { expected: u64, actual: u64 },
    GenerationMustIncrease { current: u64, requested: u64 },
    InvalidSequence,
    UnsupportedFrameKind,
    ReplayOrOutOfOrder { last_accepted: u64, received: u64 },
    CorrelationIdPayloadMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerSessionGuard {
    worker_id: String,
    generation: u64,
    last_sequence: u64,
    last_telemetry_correlation_id: Option<u64>,
    last_telemetry_payload_hash: Option<[u8; 32]>,
    last_app_request1_correlation_id: Option<u64>,
    last_app_request1_payload_hash: Option<[u8; 32]>,
    last_app_request2_correlation_id: Option<u64>,
    last_app_request2_payload_hash: Option<[u8; 32]>,
    diagnostics: WorkerSequenceDiagnostics,
}

impl WorkerSessionGuard {
    pub fn new(worker_id: impl Into<String>, generation: u64) -> Result<Self, WorkerSessionError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty()
            || worker_id.len() >= 64
            || !worker_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err(WorkerSessionError::InvalidWorkerId);
        }
        if generation == 0 {
            return Err(WorkerSessionError::InvalidGeneration);
        }
        Ok(Self {
            worker_id,
            generation,
            last_sequence: 0,
            last_telemetry_correlation_id: None,
            last_telemetry_payload_hash: None,
            last_app_request1_correlation_id: None,
            last_app_request1_payload_hash: None,
            last_app_request2_correlation_id: None,
            last_app_request2_payload_hash: None,
            diagnostics: WorkerSequenceDiagnostics {
                generation,
                ..Default::default()
            },
        })
    }

    /// Header-only preview never authorizes an idempotent telemetry retry.
    /// A retry is accepted only when the original payload bytes are supplied.
    pub fn preview(
        &self,
        frame: &WorkerFrameHeader,
    ) -> Result<SequenceAcceptance, WorkerSessionError> {
        self.preview_with_hash(frame, None)
    }

    pub fn preview_with_payload(
        &self,
        frame: &WorkerFrameHeader,
        payload: &[u8],
    ) -> Result<SequenceAcceptance, WorkerSessionError> {
        let digest: [u8; 32] = Sha256::digest(payload).into();
        self.preview_with_hash(frame, Some(digest))
    }

    fn preview_with_hash(
        &self,
        frame: &WorkerFrameHeader,
        payload_hash: Option<[u8; 32]>,
    ) -> Result<SequenceAcceptance, WorkerSessionError> {
        if !matches!(
            frame.kind,
            crate::worker_contract::WorkerFrameKind::TelemetryBatch
                | crate::worker_contract::WorkerFrameKind::AppRequest1
                | crate::worker_contract::WorkerFrameKind::AppRequest2
        ) {
            return Err(WorkerSessionError::UnsupportedFrameKind);
        }
        if frame.worker_id != self.worker_id {
            return Err(WorkerSessionError::WorkerIdentityMismatch {
                expected: self.worker_id.clone(),
                actual: frame.worker_id.clone(),
            });
        }
        if frame.station_generation != self.generation {
            return Err(WorkerSessionError::StaleGeneration {
                expected: self.generation,
                actual: frame.station_generation,
            });
        }
        if frame.sequence == 0 {
            return Err(WorkerSessionError::InvalidSequence);
        }
        let retry_hash = match frame.kind {
            crate::worker_contract::WorkerFrameKind::TelemetryBatch
                if frame.sequence == self.last_sequence
                    && self.last_telemetry_correlation_id == Some(frame.correlation_id) =>
            {
                Some(self.last_telemetry_payload_hash)
            }
            crate::worker_contract::WorkerFrameKind::AppRequest1
                if frame.sequence == self.last_sequence
                    && self.last_app_request1_correlation_id == Some(frame.correlation_id) =>
            {
                Some(self.last_app_request1_payload_hash)
            }
            crate::worker_contract::WorkerFrameKind::AppRequest2
                if frame.sequence == self.last_sequence
                    && self.last_app_request2_correlation_id == Some(frame.correlation_id) =>
            {
                Some(self.last_app_request2_payload_hash)
            }
            _ => None,
        };
        if let Some(expected_hash) = retry_hash {
            if payload_hash.is_some() && payload_hash == expected_hash {
                return Ok(SequenceAcceptance {
                    gap: None,
                    duplicate: true,
                });
            }
            return Err(WorkerSessionError::CorrelationIdPayloadMismatch);
        }
        if frame.sequence <= self.last_sequence {
            return Err(WorkerSessionError::ReplayOrOutOfOrder {
                last_accepted: self.last_sequence,
                received: frame.sequence,
            });
        }
        let expected = self.last_sequence.saturating_add(1);
        let gap = (frame.sequence > expected).then_some(SequenceGap {
            first_missing: expected,
            last_missing: frame.sequence - 1,
        });
        Ok(SequenceAcceptance {
            gap,
            duplicate: false,
        })
    }

    /// Commit only after the downstream bounded queue accepts the complete frame.
    pub fn commit(
        &mut self,
        frame: &WorkerFrameHeader,
    ) -> Result<SequenceAcceptance, WorkerSessionError> {
        self.commit_with_hash(frame, None)
    }

    pub fn commit_with_payload(
        &mut self,
        frame: &WorkerFrameHeader,
        payload: &[u8],
    ) -> Result<SequenceAcceptance, WorkerSessionError> {
        let digest: [u8; 32] = Sha256::digest(payload).into();
        self.commit_with_hash(frame, Some(digest))
    }

    fn commit_with_hash(
        &mut self,
        frame: &WorkerFrameHeader,
        payload_hash: Option<[u8; 32]>,
    ) -> Result<SequenceAcceptance, WorkerSessionError> {
        let acceptance = self.preview_with_hash(frame, payload_hash)?;
        if !acceptance.duplicate {
            // Commit diagnostics only after the caller has successfully admitted
            // the complete frame to the bounded downstream ingress.
            self.diagnostics.accepted_frames = self.diagnostics.accepted_frames.saturating_add(1);
            self.diagnostics.last_accepted_sequence = frame.sequence;
            if let Some(gap) = acceptance.gap.as_ref() {
                let missing = gap
                    .last_missing
                    .saturating_sub(gap.first_missing)
                    .saturating_add(1);
                self.diagnostics.frame_gap_events =
                    self.diagnostics.frame_gap_events.saturating_add(1);
                self.diagnostics.missing_frames =
                    self.diagnostics.missing_frames.saturating_add(missing);
                self.diagnostics.last_gap = Some(gap.clone());
            }
            self.last_sequence = frame.sequence;
            let is_telemetry =
                frame.kind == crate::worker_contract::WorkerFrameKind::TelemetryBatch;
            self.last_telemetry_correlation_id = is_telemetry.then_some(frame.correlation_id);
            self.last_telemetry_payload_hash = if is_telemetry { payload_hash } else { None };
            let is_app_request1 =
                frame.kind == crate::worker_contract::WorkerFrameKind::AppRequest1;
            self.last_app_request1_correlation_id = is_app_request1.then_some(frame.correlation_id);
            self.last_app_request1_payload_hash = if is_app_request1 { payload_hash } else { None };
            let is_app_request2 =
                frame.kind == crate::worker_contract::WorkerFrameKind::AppRequest2;
            self.last_app_request2_correlation_id = is_app_request2.then_some(frame.correlation_id);
            self.last_app_request2_payload_hash = if is_app_request2 { payload_hash } else { None };
        }
        Ok(acceptance)
    }

    pub fn accept(
        &mut self,
        frame: &WorkerFrameHeader,
    ) -> Result<SequenceAcceptance, WorkerSessionError> {
        self.commit(frame)
    }

    /// A restarted Worker gets a new generation; old frames remain fenced out.
    pub fn advance_generation(&mut self, generation: u64) -> Result<(), WorkerSessionError> {
        if generation <= self.generation {
            return Err(WorkerSessionError::GenerationMustIncrease {
                current: self.generation,
                requested: generation,
            });
        }
        self.generation = generation;
        self.last_sequence = 0;
        self.last_telemetry_correlation_id = None;
        self.last_telemetry_payload_hash = None;
        self.last_app_request1_correlation_id = None;
        self.last_app_request1_payload_hash = None;
        self.last_app_request2_correlation_id = None;
        self.last_app_request2_payload_hash = None;
        self.diagnostics = WorkerSequenceDiagnostics {
            generation,
            ..Default::default()
        };
        Ok(())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn last_sequence(&self) -> u64 {
        self.last_sequence
    }

    /// Snapshot of bounded in-memory frame-gap diagnostics for this generation.
    pub fn diagnostics(&self) -> WorkerSequenceDiagnostics {
        self.diagnostics.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_contract::{WorkerFrameHeader, WorkerFrameKind};

    fn frame(worker: &str, generation: u64, sequence: u64) -> WorkerFrameHeader {
        WorkerFrameHeader {
            kind: WorkerFrameKind::TelemetryBatch,
            flags: 0,
            payload_len: 0,
            worker_id: worker.into(),
            station_generation: generation,
            sequence,
            correlation_id: 100 + sequence,
        }
    }

    #[test]
    fn accepts_monotonic_sequence_and_reports_gaps() {
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        assert_eq!(
            guard.accept(&frame("worker-a", 7, 1)),
            Ok(SequenceAcceptance {
                gap: None,
                duplicate: false
            })
        );
        assert_eq!(
            guard.accept(&frame("worker-a", 7, 4)),
            Ok(SequenceAcceptance {
                gap: Some(SequenceGap {
                    first_missing: 2,
                    last_missing: 3
                }),
                duplicate: false,
            })
        );
        assert_eq!(guard.last_sequence(), 4);
        let diagnostics = guard.diagnostics();
        assert_eq!(diagnostics.generation, 7);
        assert_eq!(diagnostics.accepted_frames, 2);
        assert_eq!(diagnostics.frame_gap_events, 1);
        assert_eq!(diagnostics.missing_frames, 2);
        assert_eq!(diagnostics.last_accepted_sequence, 4);
        assert_eq!(
            diagnostics.last_gap,
            Some(SequenceGap {
                first_missing: 2,
                last_missing: 3
            })
        );
    }

    #[test]
    fn rejects_duplicate_and_out_of_order_frames() {
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        guard.accept(&frame("worker-a", 7, 3)).unwrap();
        let mut changed_retry = frame("worker-a", 7, 3);
        changed_retry.correlation_id = 9999;
        assert_eq!(
            guard.accept(&changed_retry),
            Err(WorkerSessionError::ReplayOrOutOfOrder {
                last_accepted: 3,
                received: 3
            })
        );
        assert!(matches!(
            guard.accept(&frame("worker-a", 7, 2)),
            Err(WorkerSessionError::ReplayOrOutOfOrder { .. })
        ));
    }

    #[test]
    fn exact_retry_of_last_app_request1_frame_is_idempotently_accepted() {
        use crate::worker_contract::WorkerFrameKind;
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        let mut request = frame("worker-a", 7, 1);
        request.kind = WorkerFrameKind::AppRequest1;
        request.correlation_id = 9002;
        let payload = br#"{"rpc_id":"one","value":42}"#;
        assert!(
            !guard
                .preview_with_payload(&request, payload)
                .unwrap()
                .duplicate
        );
        guard.commit_with_payload(&request, payload).unwrap();
        assert!(
            guard
                .preview_with_payload(&request, payload)
                .unwrap()
                .duplicate
        );
        assert_eq!(
            guard.preview_with_payload(&request, br#"{"rpc_id":"one","value":43}"#),
            Err(WorkerSessionError::CorrelationIdPayloadMismatch)
        );
    }

    #[test]
    fn exact_retry_of_last_app_request2_frame_is_idempotently_accepted() {
        use crate::worker_contract::WorkerFrameKind;
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        let mut request = frame("worker-a", 7, 1);
        request.kind = WorkerFrameKind::AppRequest2;
        request.correlation_id = 9003;
        let payload = br#"{"action":"claim","rpc_id":"cov-one"}"#;
        assert!(
            !guard
                .preview_with_payload(&request, payload)
                .unwrap()
                .duplicate
        );
        guard.commit_with_payload(&request, payload).unwrap();
        assert!(
            guard
                .preview_with_payload(&request, payload)
                .unwrap()
                .duplicate
        );
        assert_eq!(
            guard.preview_with_payload(&request, br#"{"action":"complete","rpc_id":"cov-one"}"#),
            Err(WorkerSessionError::CorrelationIdPayloadMismatch)
        );
    }

    #[test]
    fn exact_retry_of_last_telemetry_frame_is_idempotently_accepted() {
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        let mut original = frame("worker-a", 7, 1);
        original.correlation_id = 9001;
        let payload = br#"{"items":[{"point_id":"AI-1","value":21.5}]}"#;
        assert_eq!(
            guard.commit_with_payload(&original, payload),
            Ok(SequenceAcceptance {
                gap: None,
                duplicate: false,
            })
        );
        assert_eq!(
            guard.preview_with_payload(&original, payload),
            Ok(SequenceAcceptance {
                gap: None,
                duplicate: true,
            })
        );
        assert_eq!(
            guard.commit_with_payload(&original, payload),
            Ok(SequenceAcceptance {
                gap: None,
                duplicate: true,
            })
        );
        assert_eq!(
            guard.preview_with_payload(&original, br#"{"items":[]}"#),
            Err(WorkerSessionError::CorrelationIdPayloadMismatch)
        );
        let mut reused_correlation = frame("worker-a", 7, 1);
        reused_correlation.correlation_id = 9002;
        assert!(matches!(
            guard.preview_with_payload(&reused_correlation, payload),
            Err(WorkerSessionError::ReplayOrOutOfOrder { .. })
        ));
        assert_eq!(guard.last_sequence(), 1);
        assert_eq!(guard.diagnostics().accepted_frames, 1);
        assert_eq!(guard.diagnostics().frame_gap_events, 0);
    }

    #[test]
    fn accepts_station_cov_delivery_rpc_with_monotonic_sequence_and_rejects_replay() {
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        let mut first = frame("worker-a", 7, 1);
        first.kind = WorkerFrameKind::AppRequest2;
        assert_eq!(
            guard.accept(&first),
            Ok(SequenceAcceptance {
                gap: None,
                duplicate: false,
            })
        );
        let mut second = frame("worker-a", 7, 2);
        second.kind = WorkerFrameKind::AppRequest2;
        assert_eq!(
            guard.accept(&second),
            Ok(SequenceAcceptance {
                gap: None,
                duplicate: false,
            })
        );
        assert_eq!(
            guard.accept(&first),
            Err(WorkerSessionError::ReplayOrOutOfOrder {
                last_accepted: 2,
                received: 1,
            })
        );
        assert_eq!(guard.last_sequence(), 2);
    }

    #[test]
    fn rejects_non_telemetry_frames_before_sequence_mutation() {
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        let mut ready = frame("worker-a", 7, 1);
        ready.kind = WorkerFrameKind::Ready;
        assert_eq!(
            guard.accept(&ready),
            Err(WorkerSessionError::UnsupportedFrameKind)
        );
        assert_eq!(guard.last_sequence(), 0);
        assert_eq!(guard.diagnostics().accepted_frames, 0);
    }

    #[test]
    fn rejects_wrong_worker_and_stale_generation() {
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        assert!(matches!(
            guard.accept(&frame("worker-b", 7, 1)),
            Err(WorkerSessionError::WorkerIdentityMismatch { .. })
        ));
        assert_eq!(
            guard.accept(&frame("worker-a", 6, 1)),
            Err(WorkerSessionError::StaleGeneration {
                expected: 7,
                actual: 6
            })
        );
    }

    #[test]
    fn generation_advance_resets_sequence_and_fences_old_frames() {
        let mut guard = WorkerSessionGuard::new("worker-a", 7).unwrap();
        guard.accept(&frame("worker-a", 7, 12)).unwrap();
        guard.advance_generation(8).unwrap();
        assert_eq!(guard.last_sequence(), 0);
        assert_eq!(guard.diagnostics().generation, 8);
        assert_eq!(guard.diagnostics().accepted_frames, 0);
        assert_eq!(guard.diagnostics().frame_gap_events, 0);
        assert_eq!(guard.diagnostics().last_gap, None);
        assert!(matches!(
            guard.accept(&frame("worker-a", 7, 13)),
            Err(WorkerSessionError::StaleGeneration { .. })
        ));
        assert_eq!(
            guard.accept(&frame("worker-a", 8, 1)),
            Ok(SequenceAcceptance {
                gap: None,
                duplicate: false,
            })
        );
        assert!(matches!(
            guard.advance_generation(8),
            Err(WorkerSessionError::GenerationMustIncrease { .. })
        ));
    }
}
