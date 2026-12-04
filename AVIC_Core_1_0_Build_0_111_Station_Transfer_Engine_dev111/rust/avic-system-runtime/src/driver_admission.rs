//! Mandatory per-Worker driver admission gate.
//!
//! Approval is scoped to one concrete Worker instance and protocol profile.
//! A protocol-family pass never approves another Worker or driver instance.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverProtocol {
    BacnetIp,
    ModbusTcp,
    ModbusRtu,
    Mqtt,
    OpcUa,
    SiemensS7,
    KnxXknx,
    Other(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriverAdmissionEvidence {
    registry_binding: bool,
    os_authenticated_channel: bool,
    resource_isolation: bool,
    fairness_verified: bool,
    fault_isolation_verified: bool,
    sequence_generation_verified: bool,
    quality_mapping_verified: bool,
    exclusive_lifecycle_verified: bool,
    observability_verified: bool,
    ci_acceptance_passed: bool,
}

impl DriverAdmissionEvidence {
    pub fn all_passed(self) -> bool {
        self.registry_binding
            && self.os_authenticated_channel
            && self.resource_isolation
            && self.fairness_verified
            && self.fault_isolation_verified
            && self.sequence_generation_verified
            && self.quality_mapping_verified
            && self.exclusive_lifecycle_verified
            && self.observability_verified
            && self.ci_acceptance_passed
    }

    pub fn missing(self) -> Vec<&'static str> {
        let checks = [
            (self.registry_binding, "registry_binding"),
            (self.os_authenticated_channel, "os_authenticated_channel"),
            (self.resource_isolation, "resource_isolation"),
            (self.fairness_verified, "fairness_verified"),
            (self.fault_isolation_verified, "fault_isolation_verified"),
            (
                self.sequence_generation_verified,
                "sequence_generation_verified",
            ),
            (self.quality_mapping_verified, "quality_mapping_verified"),
            (
                self.exclusive_lifecycle_verified,
                "exclusive_lifecycle_verified",
            ),
            (self.observability_verified, "observability_verified"),
            (self.ci_acceptance_passed, "ci_acceptance_passed"),
        ];
        checks
            .into_iter()
            .filter_map(|(passed, name)| (!passed).then_some(name))
            .collect()
    }
}

/// Unforgeable approval value: fields are private and it can only be created
/// after all ten checks pass for this exact Worker ID and protocol profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverAdmissionApproval {
    worker_id: String,
    protocol: DriverProtocol,
}

impl DriverAdmissionApproval {
    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }
    pub fn protocol(&self) -> &DriverProtocol {
        &self.protocol
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverAdmissionError {
    InvalidWorkerId,
    MissingEvidence(Vec<&'static str>),
}

pub struct DriverAdmissionGate;

#[cfg(test)]
pub(crate) fn test_complete_evidence() -> DriverAdmissionEvidence {
    DriverAdmissionEvidence {
        registry_binding: true,
        os_authenticated_channel: true,
        resource_isolation: true,
        fairness_verified: true,
        fault_isolation_verified: true,
        sequence_generation_verified: true,
        quality_mapping_verified: true,
        exclusive_lifecycle_verified: true,
        observability_verified: true,
        ci_acceptance_passed: true,
    }
}

impl DriverAdmissionGate {
    pub fn evaluate(
        worker_id: impl Into<String>,
        protocol: DriverProtocol,
        evidence: DriverAdmissionEvidence,
    ) -> Result<DriverAdmissionApproval, DriverAdmissionError> {
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty()
            || worker_id.len() >= 64
            || !worker_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err(DriverAdmissionError::InvalidWorkerId);
        }
        let missing = evidence.missing();
        if !missing.is_empty() {
            return Err(DriverAdmissionError::MissingEvidence(missing));
        }
        Ok(DriverAdmissionApproval {
            worker_id,
            protocol,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete() -> DriverAdmissionEvidence {
        DriverAdmissionEvidence {
            registry_binding: true,
            os_authenticated_channel: true,
            resource_isolation: true,
            fairness_verified: true,
            fault_isolation_verified: true,
            sequence_generation_verified: true,
            quality_mapping_verified: true,
            exclusive_lifecycle_verified: true,
            observability_verified: true,
            ci_acceptance_passed: true,
        }
    }

    #[test]
    fn missing_evidence_fails_closed_and_lists_every_gap() {
        let error = DriverAdmissionGate::evaluate(
            "bacnet-site-a",
            DriverProtocol::BacnetIp,
            DriverAdmissionEvidence::default(),
        )
        .unwrap_err();
        assert!(matches!(error, DriverAdmissionError::MissingEvidence(gaps) if gaps.len() == 10));
    }

    #[test]
    fn approval_is_scoped_to_one_worker_and_protocol() {
        let approval =
            DriverAdmissionGate::evaluate("modbus-site-a", DriverProtocol::ModbusTcp, complete())
                .unwrap();
        assert_eq!(approval.worker_id(), "modbus-site-a");
        assert_eq!(approval.protocol(), &DriverProtocol::ModbusTcp);
    }

    #[test]
    fn invalid_worker_identity_cannot_be_approved() {
        assert_eq!(
            DriverAdmissionGate::evaluate("../bacnet", DriverProtocol::BacnetIp, complete()),
            Err(DriverAdmissionError::InvalidWorkerId)
        );
    }

    #[test]
    fn one_missing_ci_result_prevents_admission() {
        let mut evidence = complete();
        evidence.ci_acceptance_passed = false;
        assert_eq!(
            DriverAdmissionGate::evaluate("knx-edge", DriverProtocol::KnxXknx, evidence),
            Err(DriverAdmissionError::MissingEvidence(vec![
                "ci_acceptance_passed"
            ]))
        );
    }
}
