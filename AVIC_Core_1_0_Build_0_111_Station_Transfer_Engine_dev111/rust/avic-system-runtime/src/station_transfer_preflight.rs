//! Niagara-style, read-only Station Transfer dependency preflight.
//!
//! The evaluator is deliberately separate from Stage/Activate. Callers must
//! construct requirements from authenticated package metadata and target facts
//! from the target platform agent; untrusted UI input is not evidence.
//! A successful report is necessary, but not sufficient, for deployment.

use crate::driver_admission::DriverProtocol;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RuntimeVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl RuntimeVersion {
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StationPlatform {
    Windows,
    Linux,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerRequirement {
    pub driver_instance_id: String,
    pub protocol: DriverProtocol,
    pub profile_id: String,
    pub minimum_version: RuntimeVersion,
    pub ipc_abi_major: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerTargetCapability {
    pub protocol: DriverProtocol,
    pub profile_id: String,
    pub installed_version: RuntimeVersion,
    pub ipc_abi_major: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationTransferRequirements {
    pub station_id: String,
    pub minimum_station_runtime: RuntimeVersion,
    pub required_runtime_api_major: u16,
    pub supported_platforms: Vec<StationPlatform>,
    pub workers: Vec<WorkerRequirement>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationTransferTarget {
    pub platform: StationPlatform,
    pub station_runtime: Option<RuntimeVersion>,
    pub runtime_api_major: Option<u16>,
    pub worker_capabilities: Vec<WorkerTargetCapability>,
    pub supports_atomic_generation_switch: bool,
    pub supports_worker_readiness_attestation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreflightSeverity {
    Blocker,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightFinding {
    pub code: &'static str,
    pub severity: PreflightSeverity,
    pub subject: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationTransferPreflightReport {
    pub station_id: String,
    pub findings: Vec<PreflightFinding>,
}

impl StationTransferPreflightReport {
    pub fn is_compatible(&self) -> bool {
        !self
            .findings
            .iter()
            .any(|finding| finding.severity == PreflightSeverity::Blocker)
    }

    pub fn blockers(&self) -> impl Iterator<Item = &PreflightFinding> {
        self.findings
            .iter()
            .filter(|finding| finding.severity == PreflightSeverity::Blocker)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &PreflightFinding> {
        self.findings
            .iter()
            .filter(|finding| finding.severity == PreflightSeverity::Warning)
    }
}

/// Compare required package dependencies with facts reported by the target.
/// Missing, duplicate, or incompatible dependencies fail closed.
pub fn evaluate_station_transfer_preflight(
    requirements: &StationTransferRequirements,
    target: &StationTransferTarget,
) -> StationTransferPreflightReport {
    let mut findings = Vec::new();
    let mut required_ids = BTreeSet::new();

    if requirements.station_id.trim().is_empty() {
        findings.push(finding(
            "station_id_missing",
            PreflightSeverity::Blocker,
            "station",
            "The transfer package has no stable Station ID.",
        ));
    }
    if requirements.supported_platforms.is_empty() {
        findings.push(finding(
            "supported_platforms_missing",
            PreflightSeverity::Blocker,
            "platform",
            "The authenticated package does not declare supported target platforms.",
        ));
    } else if !requirements.supported_platforms.contains(&target.platform) {
        findings.push(finding(
            "target_platform_unsupported",
            PreflightSeverity::Blocker,
            "platform",
            "The target operating system is not supported by this Station package.",
        ));
    }
    if requirements.workers.is_empty() {
        findings.push(finding(
            "worker_requirements_missing",
            PreflightSeverity::Blocker,
            "workers",
            "No authenticated Worker dependency inventory is available.",
        ));
    }

    match target.station_runtime {
        None => findings.push(finding(
            "station_runtime_missing",
            PreflightSeverity::Blocker,
            "station-runtime",
            "The target has no reported Station Runtime version.",
        )),
        Some(installed) if installed < requirements.minimum_station_runtime => {
            findings.push(finding(
                "station_runtime_too_old",
                PreflightSeverity::Blocker,
                "station-runtime",
                "The installed Station Runtime is below the package minimum.",
            ))
        }
        _ => {}
    }
    match target.runtime_api_major {
        None => findings.push(finding(
            "runtime_api_unknown",
            PreflightSeverity::Blocker,
            "runtime-api",
            "The target Runtime API/contract version is unknown.",
        )),
        Some(major) if major != requirements.required_runtime_api_major => findings.push(finding(
            "runtime_api_incompatible",
            PreflightSeverity::Blocker,
            "runtime-api",
            "The target Runtime API major does not match the package requirement.",
        )),
        _ => {}
    }

    if !target.supports_atomic_generation_switch {
        findings.push(finding(
            "atomic_generation_switch_unsupported",
            PreflightSeverity::Blocker,
            "deployment",
            "The target cannot atomically activate a generation-fenced Station artifact.",
        ));
    }
    if !target.supports_worker_readiness_attestation {
        findings.push(finding(
            "worker_readiness_attestation_unsupported",
            PreflightSeverity::Blocker,
            "deployment",
            "The target cannot attest Worker readiness before activation confirmation.",
        ));
    }

    for requirement in &requirements.workers {
        if requirement.driver_instance_id.trim().is_empty()
            || requirement.profile_id.trim().is_empty()
            || !required_ids.insert(requirement.driver_instance_id.as_str())
        {
            findings.push(finding(
                "worker_requirement_invalid",
                PreflightSeverity::Blocker,
                &requirement.driver_instance_id,
                "Worker dependency identity is empty or duplicated.",
            ));
            continue;
        }
        let matches: Vec<_> = target
            .worker_capabilities
            .iter()
            .filter(|capability| {
                capability.protocol == requirement.protocol
                    && capability.profile_id == requirement.profile_id
            })
            .collect();
        match matches.as_slice() {
            [] => findings.push(finding(
                "worker_profile_missing",
                PreflightSeverity::Blocker,
                &requirement.driver_instance_id,
                "The target does not provide the required protocol Worker profile.",
            )),
            [_first, _second, ..] => findings.push(finding(
                "worker_profile_ambiguous",
                PreflightSeverity::Blocker,
                &requirement.driver_instance_id,
                "The target reports duplicate capabilities for the required Worker profile.",
            )),
            [installed] => {
                if installed.installed_version < requirement.minimum_version {
                    findings.push(finding(
                        "worker_version_too_old",
                        PreflightSeverity::Blocker,
                        &requirement.driver_instance_id,
                        "The installed Worker version is below the package minimum.",
                    ));
                }
                if installed.ipc_abi_major != requirement.ipc_abi_major {
                    findings.push(finding(
                        "worker_ipc_abi_incompatible",
                        PreflightSeverity::Blocker,
                        &requirement.driver_instance_id,
                        "The installed Worker IPC ABI major does not match the package.",
                    ));
                }
            }
        }
    }

    StationTransferPreflightReport {
        station_id: requirements.station_id.clone(),
        findings,
    }
}

fn finding(
    code: &'static str,
    severity: PreflightSeverity,
    subject: &str,
    detail: &str,
) -> PreflightFinding {
    PreflightFinding {
        code,
        severity,
        subject: subject.to_owned(),
        detail: detail.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn requirements() -> StationTransferRequirements {
        StationTransferRequirements {
            station_id: "ahu-main".into(),
            minimum_station_runtime: RuntimeVersion::new(1, 4, 0),
            required_runtime_api_major: 2,
            supported_platforms: vec![StationPlatform::Windows, StationPlatform::Linux],
            workers: vec![WorkerRequirement {
                driver_instance_id: "bacnet-ahu".into(),
                protocol: DriverProtocol::BacnetIp,
                profile_id: "bacnet-ip-v1".into(),
                minimum_version: RuntimeVersion::new(1, 2, 0),
                ipc_abi_major: 1,
            }],
        }
    }

    fn target() -> StationTransferTarget {
        StationTransferTarget {
            platform: StationPlatform::Windows,
            station_runtime: Some(RuntimeVersion::new(1, 5, 0)),
            runtime_api_major: Some(2),
            worker_capabilities: vec![WorkerTargetCapability {
                protocol: DriverProtocol::BacnetIp,
                profile_id: "bacnet-ip-v1".into(),
                installed_version: RuntimeVersion::new(1, 3, 0),
                ipc_abi_major: 1,
            }],
            supports_atomic_generation_switch: true,
            supports_worker_readiness_attestation: true,
        }
    }

    #[test]
    fn compatible_target_passes_dependency_preflight() {
        let report = evaluate_station_transfer_preflight(&requirements(), &target());
        assert!(report.is_compatible());
        assert_eq!(report.blockers().count(), 0);
    }

    #[test]
    fn missing_runtime_and_worker_dependencies_block_transfer() {
        let mut target = target();
        target.station_runtime = None;
        target.worker_capabilities.clear();
        let report = evaluate_station_transfer_preflight(&requirements(), &target);
        let codes: BTreeSet<_> = report.blockers().map(|finding| finding.code).collect();
        assert!(codes.contains("station_runtime_missing"));
        assert!(codes.contains("worker_profile_missing"));
    }

    #[test]
    fn runtime_api_worker_version_and_abi_mismatches_block_transfer() {
        let mut target = target();
        target.runtime_api_major = Some(3);
        target.worker_capabilities[0].installed_version = RuntimeVersion::new(1, 0, 0);
        target.worker_capabilities[0].ipc_abi_major = 9;
        let report = evaluate_station_transfer_preflight(&requirements(), &target);
        let codes: BTreeSet<_> = report.blockers().map(|finding| finding.code).collect();
        assert!(codes.contains("runtime_api_incompatible"));
        assert!(codes.contains("worker_version_too_old"));
        assert!(codes.contains("worker_ipc_abi_incompatible"));
    }

    #[test]
    fn duplicate_target_profile_is_ambiguous_and_fails_closed() {
        let mut target = target();
        target
            .worker_capabilities
            .push(target.worker_capabilities[0].clone());
        let report = evaluate_station_transfer_preflight(&requirements(), &target);
        assert!(report
            .blockers()
            .any(|finding| finding.code == "worker_profile_ambiguous"));
    }

    #[test]
    fn unsupported_target_platform_blocks_transfer() {
        let mut requirements = requirements();
        requirements.supported_platforms = vec![StationPlatform::Linux];
        let report = evaluate_station_transfer_preflight(&requirements, &target());
        assert!(report
            .blockers()
            .any(|finding| finding.code == "target_platform_unsupported"));
    }

    #[test]
    fn missing_generation_switch_or_readiness_support_blocks_transfer() {
        let mut target = target();
        target.supports_atomic_generation_switch = false;
        target.supports_worker_readiness_attestation = false;
        let report = evaluate_station_transfer_preflight(&requirements(), &target);
        let codes: BTreeSet<_> = report.blockers().map(|finding| finding.code).collect();
        assert!(codes.contains("atomic_generation_switch_unsupported"));
        assert!(codes.contains("worker_readiness_attestation_unsupported"));
    }
}
