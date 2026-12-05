//! Versioned contracts for signals exchanged between independent Applications.
//!
//! Contracts describe typed logical signals only. They do not grant command
//! authority, bypass the Station Command Engine, or bind physical device points.

use crate::{project_model::SystemProject, PortType};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const APPLICATION_INTERFACE_SCHEMA_VERSION: u16 = 1;
pub const MAX_INTERFACE_CONTRACTS: usize = 16_384;
pub const MAX_INTERFACE_SIGNALS: usize = 65_536;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceSignalAccess {
    ReadOnly,
    /// This is a request only; physical writes still require Command Engine admission.
    CommandRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterfaceSignal {
    pub id: String,
    pub producer_signal_id: String,
    pub consumer_signal_id: String,
    pub value_type: PortType,
    pub access: InterfaceSignalAccess,
    pub max_age_ms: u32,
    pub allow_uncertain: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationInterfaceContract {
    pub schema_version: u16,
    pub id: String,
    pub revision: u64,
    pub producer_application_id: String,
    pub consumer_application_id: String,
    pub signals: Vec<InterfaceSignal>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InterfaceContractError {
    TooManyContracts,
    TooManySignals,
    InvalidSchemaVersion(String),
    InvalidContractId(String),
    InvalidContractRevision(String),
    DuplicateContractId(String),
    UnknownProducerApplication(String),
    UnknownConsumerApplication(String),
    SelfReferencingContract(String),
    InvalidSignalId(String),
    DuplicateSignalId(String),
    InvalidSignalEndpoint(String),
    DuplicateConsumerEndpoint(String),
    InvalidSignalFreshness(String),
}

pub fn validate_interface_contracts(
    project: &SystemProject,
    contracts: &[ApplicationInterfaceContract],
) -> Result<(), InterfaceContractError> {
    if contracts.len() > MAX_INTERFACE_CONTRACTS {
        return Err(InterfaceContractError::TooManyContracts);
    }
    let total_signals: usize = contracts
        .iter()
        .map(|contract| contract.signals.len())
        .sum();
    if total_signals > MAX_INTERFACE_SIGNALS {
        return Err(InterfaceContractError::TooManySignals);
    }
    let applications: BTreeSet<&str> = project
        .applications
        .iter()
        .map(|application| application.id.as_str())
        .collect();
    let mut contract_ids = BTreeSet::new();
    // Producer fan-out is valid. A consumer input has exactly one producer.
    let mut consumer_endpoints = BTreeSet::new();

    for contract in contracts {
        if contract.schema_version != APPLICATION_INTERFACE_SCHEMA_VERSION {
            return Err(InterfaceContractError::InvalidSchemaVersion(
                contract.id.clone(),
            ));
        }
        if !valid_id(&contract.id) {
            return Err(InterfaceContractError::InvalidContractId(
                contract.id.clone(),
            ));
        }
        if contract.revision == 0 {
            return Err(InterfaceContractError::InvalidContractRevision(
                contract.id.clone(),
            ));
        }
        if !contract_ids.insert(contract.id.as_str()) {
            return Err(InterfaceContractError::DuplicateContractId(
                contract.id.clone(),
            ));
        }
        if !applications.contains(contract.producer_application_id.as_str()) {
            return Err(InterfaceContractError::UnknownProducerApplication(
                contract.producer_application_id.clone(),
            ));
        }
        if !applications.contains(contract.consumer_application_id.as_str()) {
            return Err(InterfaceContractError::UnknownConsumerApplication(
                contract.consumer_application_id.clone(),
            ));
        }
        if contract.producer_application_id == contract.consumer_application_id {
            return Err(InterfaceContractError::SelfReferencingContract(
                contract.id.clone(),
            ));
        }
        let mut signal_ids = BTreeSet::new();
        for signal in &contract.signals {
            if !valid_id(&signal.id) {
                return Err(InterfaceContractError::InvalidSignalId(signal.id.clone()));
            }
            if !signal_ids.insert(signal.id.as_str()) {
                return Err(InterfaceContractError::DuplicateSignalId(signal.id.clone()));
            }
            if !valid_id(&signal.producer_signal_id) || !valid_id(&signal.consumer_signal_id) {
                return Err(InterfaceContractError::InvalidSignalEndpoint(
                    signal.id.clone(),
                ));
            }
            if !consumer_endpoints.insert((
                contract.consumer_application_id.as_str(),
                signal.consumer_signal_id.as_str(),
            )) {
                return Err(InterfaceContractError::DuplicateConsumerEndpoint(
                    signal.consumer_signal_id.clone(),
                ));
            }
            if signal.max_age_ms == 0 {
                return Err(InterfaceContractError::InvalidSignalFreshness(
                    signal.id.clone(),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project_model::{Application, ApplicationKind, ExecutionTarget},
        FbdGraph,
    };

    fn project() -> SystemProject {
        SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![
                Application {
                    id: "scada-app".into(),
                    name: "SCADA".into(),
                    kind: ApplicationKind::Scada,
                    target: ExecutionTarget::ScadaHost {
                        host_id: "host-a".into(),
                    },
                    revision: 1,
                    graph: FbdGraph::default(),
                    pages: vec![],
                },
                Application {
                    id: "controller-app".into(),
                    name: "AHU Controller".into(),
                    kind: ApplicationKind::Controller,
                    target: ExecutionTarget::Controller {
                        controller_id: "ctrl-a".into(),
                    },
                    revision: 1,
                    graph: FbdGraph::default(),
                    pages: vec![],
                },
            ],
        }
    }

    fn contract(id: &str, consumer_signal_id: &str) -> ApplicationInterfaceContract {
        ApplicationInterfaceContract {
            schema_version: APPLICATION_INTERFACE_SCHEMA_VERSION,
            id: id.into(),
            revision: 1,
            producer_application_id: "controller-app".into(),
            consumer_application_id: "scada-app".into(),
            signals: vec![InterfaceSignal {
                id: "supply-temp".into(),
                producer_signal_id: "ahu.supply_temp".into(),
                consumer_signal_id: consumer_signal_id.into(),
                value_type: PortType {
                    scalar: crate::ScalarType::F64,
                    unit: crate::Unit::Celsius,
                },
                access: InterfaceSignalAccess::ReadOnly,
                max_age_ms: 5000,
                allow_uncertain: true,
            }],
        }
    }

    #[test]
    fn contract_accepts_typed_controller_to_scada_signal() {
        assert_eq!(
            validate_interface_contracts(
                &project(),
                &[contract("ahu-scada", "graphics.supply_temp")]
            ),
            Ok(())
        );
    }

    #[test]
    fn producer_signal_can_fan_out_to_multiple_consumers() {
        let second = contract("ahu-trend", "trend.supply_temp");
        assert_eq!(
            validate_interface_contracts(
                &project(),
                &[contract("ahu-scada", "graphics.supply_temp"), second]
            ),
            Ok(())
        );
    }

    #[test]
    fn consumer_input_cannot_have_two_producers() {
        let first = contract("ahu-scada", "graphics.supply_temp");
        let mut second = contract("scada-ahu", "graphics.supply_temp");
        // A different producer signal in the same producer application
        // must not be allowed to drive the already-owned consumer input.
        second.signals[0].producer_signal_id = "ahu.backup_supply_temp".into();
        assert_eq!(
            validate_interface_contracts(&project(), &[first, second]),
            Err(InterfaceContractError::DuplicateConsumerEndpoint(
                "graphics.supply_temp".into()
            ))
        );
    }

    #[test]
    fn contract_rejects_unknown_application_and_self_reference() {
        let mut unknown = contract("unknown", "graphics.supply_temp");
        unknown.consumer_application_id = "missing-app".into();
        assert_eq!(
            validate_interface_contracts(&project(), &[unknown]),
            Err(InterfaceContractError::UnknownConsumerApplication(
                "missing-app".into()
            ))
        );
        let mut self_ref = contract("self", "graphics.supply_temp");
        self_ref.consumer_application_id = self_ref.producer_application_id.clone();
        assert_eq!(
            validate_interface_contracts(&project(), &[self_ref]),
            Err(InterfaceContractError::SelfReferencingContract(
                "self".into()
            ))
        );
    }

    #[test]
    fn contract_rejects_zero_freshness_and_wrong_schema() {
        let mut stale = contract("stale", "graphics.supply_temp");
        stale.signals[0].max_age_ms = 0;
        assert_eq!(
            validate_interface_contracts(&project(), &[stale]),
            Err(InterfaceContractError::InvalidSignalFreshness(
                "supply-temp".into()
            ))
        );
        let mut future = contract("future", "graphics.supply_temp");
        future.schema_version = 2;
        assert_eq!(
            validate_interface_contracts(&project(), &[future]),
            Err(InterfaceContractError::InvalidSchemaVersion(
                "future".into()
            ))
        );
    }

    #[test]
    fn command_request_is_not_command_authority() {
        let mut request = contract("request", "controller.setpoint_request");
        request.signals[0].access = InterfaceSignalAccess::CommandRequest;
        assert_eq!(validate_interface_contracts(&project(), &[request]), Ok(()));
        // This model has no API that writes a physical point.
    }
}
