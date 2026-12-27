//! Deterministic, side-effect-free LEASE → ARB → VALID admission primitives.
//!
//! This module does not dispatch commands, mutate Point Runtime, or perform
//! protocol writes. Host Control invokes these LEASE → ARB → VALID gates before
//! it reserves a durable command and dispatches through the authenticated
//! Worker command channel. DEVICE_ACK and independent READBACK are validated
//! after the protocol worker returns; this module never treats admission as ACK.

use avic_engineering_core::station_model::{
    Point as StationPoint, PointAccess, PointDirection, PointOwner, ScalarType,
};
use std::collections::BTreeSet;

pub use crate::command_authority::CommandPriority;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CommandOperation {
    Write,
    Start,
    Stop,
    Relinquish,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CommandValue {
    /// BACnet NULL used to relinquish one Priority_Array slot.
    Null,
    Boolean(bool),
    Signed(i64),
    Unsigned(u64),
    Number(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointDataType {
    Boolean,
    Signed,
    Unsigned,
    Number,
}

impl CommandValue {
    fn data_type(self) -> Option<PointDataType> {
        match self {
            Self::Null => None,
            Self::Boolean(_) => Some(PointDataType::Boolean),
            Self::Signed(_) => Some(PointDataType::Signed),
            Self::Unsigned(_) => Some(PointDataType::Unsigned),
            Self::Number(_) => Some(PointDataType::Number),
        }
    }

    fn numeric_value(self) -> Option<f64> {
        match self {
            Self::Signed(value) => Some(value as f64),
            Self::Unsigned(value) => Some(value as f64),
            Self::Number(value) if value.is_finite() => Some(value),
            Self::Null | Self::Boolean(_) | Self::Number(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessLease {
    pub lease_id: String,
    pub principal_id: String,
    pub station_id: String,
    pub point_scope: BTreeSet<String>,
    pub operations: BTreeSet<CommandOperation>,
    /// BACnet Priority Array slots explicitly delegated by this lease (1..=16).
    /// Empty means no BACnet priority is authorized.
    pub allowed_bacnet_priorities: BTreeSet<u8>,
    pub expires_at_ns: u64,
    pub revoked: bool,
}

/// Checks a requested BACnet Priority Array slot against the operator's
/// explicit lease delegation. Out-of-range and non-delegated slots fail closed.
pub fn lease_allows_bacnet_priority(lease: &AccessLease, priority: u64) -> bool {
    u8::try_from(priority).ok().is_some_and(|slot| {
        (1..=16).contains(&slot) && lease.allowed_bacnet_priorities.contains(&slot)
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandRequest {
    pub command_id: String,
    pub principal_id: String,
    pub station_id: String,
    pub point_id: String,
    pub operation: CommandOperation,
    pub generation: u64,
    pub fencing_epoch: u64,
    pub value: CommandValue,
    pub deadline_ns: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOwner {
    pub command_id: String,
    pub principal_id: String,
    pub priority: CommandPriority,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArbitrationSnapshot {
    pub active_generation: u64,
    pub active_fencing_epoch: u64,
    pub owner: Option<CommandOwner>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointContract {
    pub data_type: PointDataType,
    pub writable: bool,
    pub quality_good: bool,
    pub fresh: bool,
    pub interlocks_permissive: bool,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
}

/// Derive the static part of a command contract from the signed Station
/// point model and the live Runtime observation. The sole Station Runtime
/// applies its configured interlock evaluation after this base contract is built.
pub fn point_contract_from_station(
    configured: &StationPoint,
    runtime_quality_good: bool,
    runtime_generation: u64,
    runtime_receive_timestamp_ns: u64,
    now_ns: u64,
    max_age_ns: u64,
) -> Option<PointContract> {
    let proxy = configured.bacnet_proxy.as_ref()?;
    if !proxy.is_valid()
        || runtime_generation == 0
        || max_age_ns == 0
        || now_ns < runtime_receive_timestamp_ns
    {
        return None;
    }
    if !matches!(&configured.owner, PointOwner::Physical { .. })
        || !matches!(
            configured.direction,
            PointDirection::Output | PointDirection::Bidirectional
        )
    {
        return None;
    }
    let writable = matches!(
        configured.access,
        PointAccess::WriteOnly | PointAccess::ReadWrite
    );
    // The BACnet object type is part of the canonical value contract.
    // In particular, Niagara BEnumWritable may use I32 or U32 engineering
    // storage, but BACnet MSO/MSV Present_Value is dispatched as Enumerated
    // (Unsigned on the wire). Never infer the command type from scalar alone.
    let data_type = match (proxy.object_type, configured.value_type.scalar) {
        (1 | 2, ScalarType::F32 | ScalarType::F64) => PointDataType::Number,
        (4 | 5, ScalarType::Bool) => PointDataType::Boolean,
        (14 | 19, ScalarType::I32 | ScalarType::U32) => PointDataType::Unsigned,
        _ => return None,
    };
    Some(PointContract {
        data_type,
        writable,
        quality_good: runtime_quality_good,
        fresh: now_ns.saturating_sub(runtime_receive_timestamp_ns) <= max_age_ns,
        // Base contracts are deliberately non-permissive. The sole Station
        // Runtime owner replaces this sentinel with its current-generation,
        // quality- and freshness-checked interlock evaluation before Host
        // Control can run LEASE → ARB → VALID admission.
        interlocks_permissive: false,
        // The signed Station Point schema has no engineering range fields;
        // do not synthesize limits from BACnet object type or live telemetry.
        minimum: None,
        maximum: None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionStage {
    Lease,
    Arbitration,
    Validation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionDenial {
    InvalidRequest,
    LeaseMissing,
    LeaseMalformed,
    LeaseRevoked,
    LeaseExpired,
    LeasePrincipalMismatch,
    LeaseScopeMismatch,
    LeaseOperationDenied,
    DeadlineExpired,
    GenerationMismatch,
    FencingEpochMismatch,
    CommandAlreadyOwned,
    PriorityNotPermitted,
    PointReadOnly,
    PointQualityNotGood,
    PointStale,
    InterlockNotPermissive,
    DataTypeMismatch,
    NonFiniteValue,
    ValueBelowMinimum,
    ValueAboveMaximum,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AdmittedCommand {
    pub command_id: String,
    pub lease_id: String,
    pub station_id: String,
    pub point_id: String,
    pub generation: u64,
    pub fencing_epoch: u64,
    pub priority: CommandPriority,
    pub value: CommandValue,
    pub validated_at_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionFailure {
    pub stage: AdmissionStage,
    pub reason: AdmissionDenial,
}

/// Performs all three admission gates in strict order. The function is pure:
/// callers must persist/audit the decision and use a separate authenticated
/// command channel for any later dispatch.
pub fn admit_command(
    request: &CommandRequest,
    lease: Option<&AccessLease>,
    arbitration: &ArbitrationSnapshot,
    point: &PointContract,
    trusted_priority: CommandPriority,
    now_ns: u64,
) -> Result<AdmittedCommand, AdmissionFailure> {
    let deny = |stage, reason| Err(AdmissionFailure { stage, reason });

    if request.command_id.trim().is_empty()
        || request.principal_id.trim().is_empty()
        || request.station_id.trim().is_empty()
        || request.point_id.trim().is_empty()
        || request.generation == 0
        || request.fencing_epoch == 0
    {
        return deny(AdmissionStage::Lease, AdmissionDenial::InvalidRequest);
    }

    // LEASE: identity, station/point/operation scope, revocation and deadline.
    let lease = match lease {
        Some(lease) => lease,
        None => return deny(AdmissionStage::Lease, AdmissionDenial::LeaseMissing),
    };
    if lease.lease_id.trim().is_empty()
        || lease.principal_id.trim().is_empty()
        || lease.station_id.trim().is_empty()
        || lease.point_scope.is_empty()
        || lease.operations.is_empty()
    {
        return deny(AdmissionStage::Lease, AdmissionDenial::LeaseMalformed);
    }
    if lease.revoked {
        return deny(AdmissionStage::Lease, AdmissionDenial::LeaseRevoked);
    }
    if now_ns >= lease.expires_at_ns {
        return deny(AdmissionStage::Lease, AdmissionDenial::LeaseExpired);
    }
    if lease.principal_id != request.principal_id {
        return deny(
            AdmissionStage::Lease,
            AdmissionDenial::LeasePrincipalMismatch,
        );
    }
    if lease.station_id != request.station_id || !lease.point_scope.contains(&request.point_id) {
        return deny(AdmissionStage::Lease, AdmissionDenial::LeaseScopeMismatch);
    }
    if !lease.operations.contains(&request.operation) {
        return deny(AdmissionStage::Lease, AdmissionDenial::LeaseOperationDenied);
    }
    if request.deadline_ns <= now_ns || request.deadline_ns > lease.expires_at_ns {
        return deny(AdmissionStage::Lease, AdmissionDenial::DeadlineExpired);
    }

    // ARB: active generation/epoch fences stale owners; priority is server-side.
    if request.generation != arbitration.active_generation {
        return deny(
            AdmissionStage::Arbitration,
            AdmissionDenial::GenerationMismatch,
        );
    }
    if request.fencing_epoch != arbitration.active_fencing_epoch {
        return deny(
            AdmissionStage::Arbitration,
            AdmissionDenial::FencingEpochMismatch,
        );
    }
    if let Some(owner) = &arbitration.owner {
        if owner.command_id == request.command_id {
            return deny(
                AdmissionStage::Arbitration,
                AdmissionDenial::CommandAlreadyOwned,
            );
        }
        let same_principal_continuation =
            trusted_priority == owner.priority && owner.principal_id == request.principal_id;
        if trusted_priority < owner.priority
            || (trusted_priority == owner.priority && !same_principal_continuation)
        {
            return deny(
                AdmissionStage::Arbitration,
                AdmissionDenial::PriorityNotPermitted,
            );
        }
    }

    // VALID: the canonical Point contract and current safety evidence.
    if !point.writable {
        return deny(AdmissionStage::Validation, AdmissionDenial::PointReadOnly);
    }
    if !point.quality_good {
        return deny(
            AdmissionStage::Validation,
            AdmissionDenial::PointQualityNotGood,
        );
    }
    if !point.fresh {
        return deny(AdmissionStage::Validation, AdmissionDenial::PointStale);
    }
    if !point.interlocks_permissive {
        return deny(
            AdmissionStage::Validation,
            AdmissionDenial::InterlockNotPermissive,
        );
    }
    let relinquish = request.operation == CommandOperation::Relinquish;
    if relinquish != matches!(request.value, CommandValue::Null)
        || (!relinquish && request.value.data_type() != Some(point.data_type))
    {
        return deny(
            AdmissionStage::Validation,
            AdmissionDenial::DataTypeMismatch,
        );
    }
    if let Some(value) = request.value.numeric_value() {
        if point.minimum.is_some_and(|minimum| value < minimum) {
            return deny(
                AdmissionStage::Validation,
                AdmissionDenial::ValueBelowMinimum,
            );
        }
        if point.maximum.is_some_and(|maximum| value > maximum) {
            return deny(
                AdmissionStage::Validation,
                AdmissionDenial::ValueAboveMaximum,
            );
        }
    } else if matches!(request.value, CommandValue::Number(value) if !value.is_finite()) {
        return deny(AdmissionStage::Validation, AdmissionDenial::NonFiniteValue);
    }

    Ok(AdmittedCommand {
        command_id: request.command_id.clone(),
        lease_id: lease.lease_id.clone(),
        station_id: request.station_id.clone(),
        point_id: request.point_id.clone(),
        generation: request.generation,
        fencing_epoch: request.fencing_epoch,
        priority: trusted_priority,
        value: request.value,
        validated_at_ns: now_ns,
    })
}

/// BACnet-specific admission adapter. It applies the same LEASE → ARB → VALID
/// checks as every other physical command and additionally enforces the exact
/// Priority_Array slot delegated by the live lease. Callers must still reserve
/// the admitted frame in the Station command ledger before Worker dispatch.
pub fn admit_bacnet_command(
    request: &CommandRequest,
    lease: Option<&AccessLease>,
    arbitration: &ArbitrationSnapshot,
    point: &PointContract,
    trusted_priority: CommandPriority,
    bacnet_priority: u64,
    now_ns: u64,
) -> Result<AdmittedCommand, AdmissionFailure> {
    let lease = match lease {
        Some(lease) => lease,
        None => {
            return Err(AdmissionFailure {
                stage: AdmissionStage::Lease,
                reason: AdmissionDenial::LeaseMissing,
            })
        }
    };
    if !lease_allows_bacnet_priority(lease, bacnet_priority) {
        return Err(AdmissionFailure {
            stage: AdmissionStage::Lease,
            reason: AdmissionDenial::PriorityNotPermitted,
        });
    }
    admit_command(
        request,
        Some(lease),
        arbitration,
        point,
        trusted_priority,
        now_ns,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (
        CommandRequest,
        AccessLease,
        ArbitrationSnapshot,
        PointContract,
    ) {
        let request = CommandRequest {
            command_id: "cmd-001".into(),
            principal_id: "operator-7".into(),
            station_id: "station-a".into(),
            point_id: "ahu.supply_fan.enable".into(),
            operation: CommandOperation::Write,
            generation: 9,
            fencing_epoch: 4,
            value: CommandValue::Boolean(true),
            deadline_ns: 50_000,
        };
        let lease = AccessLease {
            lease_id: "lease-001".into(),
            principal_id: "operator-7".into(),
            station_id: "station-a".into(),
            point_scope: ["ahu.supply_fan.enable".into()].into_iter().collect(),
            operations: [CommandOperation::Write].into_iter().collect(),
            allowed_bacnet_priorities: (1..=16).collect(),
            expires_at_ns: 100_000,
            revoked: false,
        };
        let arbitration = ArbitrationSnapshot {
            active_generation: 9,
            active_fencing_epoch: 4,
            owner: None,
        };
        let point = PointContract {
            data_type: PointDataType::Boolean,
            writable: true,
            quality_good: true,
            fresh: true,
            interlocks_permissive: true,
            minimum: None,
            maximum: None,
        };
        (request, lease, arbitration, point)
    }

    fn physical_bacnet_point() -> StationPoint {
        StationPoint {
            id: "ahu.supply_fan.enable".into(),
            name: "Supply Fan Enable".into(),
            revision: 3,
            value_type: avic_engineering_core::station_model::PointValueType {
                scalar: ScalarType::Bool,
                dimension: avic_engineering_core::station_model::UnitDimension::Dimensionless,
                unit_code: "none".into(),
            },
            direction: PointDirection::Output,
            access: PointAccess::ReadWrite,
            owner: PointOwner::Physical {
                network_id: "bacnet-net".into(),
                driver_id: "bacnet-driver".into(),
                device_id: "ahu-1".into(),
                source_binding: "analog-output:1/present-value".into(),
            },
            quality_semantics:
                avic_engineering_core::station_model::QualitySemantics::ReportedBySource,
            bacnet_proxy: Some(avic_engineering_core::station_model::BacnetProxyExt {
                device_instance: 1001,
                object_type: 4,
                object_instance: 1,
                property_id: 85,
                array_index: None,
                write_priority: 16,
                enabled: true,
                tuning_policy_name: None,
                asn_type: None,
                facets: None,
                device_facets: None,
                conversion: None,
                description: None,
                niagara_type: None,
                property_name: None,
            }),
        }
    }

    #[test]
    fn point_contract_uses_signed_point_model_and_explicit_runtime_evidence() {
        let point = physical_bacnet_point();
        let contract =
            point_contract_from_station(&point, true, 9, 90_000, 100_000, 20_000).unwrap();
        assert_eq!(contract.data_type, PointDataType::Boolean);
        assert!(contract.writable);
        assert!(contract.quality_good);
        assert!(contract.fresh);
        assert!(!contract.interlocks_permissive);

        let stale_contract =
            point_contract_from_station(&point, true, 9, 70_000, 100_000, 20_000).unwrap();
        assert!(!stale_contract.fresh);

        // A stale Station observation must be rejected by the real BACnet
        // admission gate, not merely marked stale in the derived contract.
        let (mut request, lease, arbitration, _) = fixture();
        request.deadline_ns = 90_000;
        assert_eq!(
            admit_bacnet_command(
                &request,
                Some(&lease),
                &arbitration,
                &stale_contract,
                CommandPriority::Operator,
                16,
                70_000,
            ),
            Err(AdmissionFailure {
                stage: AdmissionStage::Validation,
                reason: AdmissionDenial::PointStale,
            })
        );
        assert!(point_contract_from_station(&point, true, 9, 90_000, 100_000, 0).is_none());

        let mut read_only = point.clone();
        read_only.access = PointAccess::ReadOnly;
        assert!(
            !point_contract_from_station(&read_only, true, 9, 90_000, 100_000, 20_000)
                .unwrap()
                .writable
        );

        // Object-specific command types must match the C Worker wire tags.
        let mut analog = point.clone();
        analog.bacnet_proxy.as_mut().unwrap().object_type = 1;
        analog.value_type.scalar = ScalarType::F64;
        assert_eq!(
            point_contract_from_station(&analog, true, 9, 90_000, 100_000, 20_000)
                .unwrap()
                .data_type,
            PointDataType::Number
        );

        let mut multistate = point.clone();
        multistate.bacnet_proxy.as_mut().unwrap().object_type = 14;
        multistate.value_type.scalar = ScalarType::I32;
        assert_eq!(
            point_contract_from_station(&multistate, true, 9, 90_000, 100_000, 20_000)
                .unwrap()
                .data_type,
            PointDataType::Unsigned
        );
        multistate.value_type.scalar = ScalarType::U32;
        assert_eq!(
            point_contract_from_station(&multistate, true, 9, 90_000, 100_000, 20_000)
                .unwrap()
                .data_type,
            PointDataType::Unsigned
        );
        multistate.value_type.scalar = ScalarType::F32;
        assert!(
            point_contract_from_station(&multistate, true, 9, 90_000, 100_000, 20_000).is_none()
        );

        let mut unsupported = point;
        unsupported.value_type.scalar = ScalarType::String;
        assert!(
            point_contract_from_station(&unsupported, true, 9, 90_000, 100_000, 20_000).is_none()
        );
    }

    #[test]
    fn base_station_bacnet_contract_never_asserts_interlock_permission() {
        let (mut request, mut lease, arbitration, _) = fixture();
        request.deadline_ns = 150_000;
        lease.expires_at_ns = 200_000;
        let station_point = physical_bacnet_point();
        let contract =
            point_contract_from_station(&station_point, true, 9, 90_000, 100_000, 20_000)
                .expect("valid physical Station Point must produce a contract");

        // This helper builds only the base point contract. It must never
        // manufacture interlock permission; Station Runtime adds the evaluated
        // result from its configured interlock rules.
        assert!(contract.writable);
        assert!(contract.quality_good);
        assert!(contract.fresh);
        assert!(!contract.interlocks_permissive);
        assert_eq!(
            admit_bacnet_command(
                &request,
                Some(&lease),
                &arbitration,
                &contract,
                CommandPriority::Operator,
                16,
                100_000,
            ),
            Err(AdmissionFailure {
                stage: AdmissionStage::Validation,
                reason: AdmissionDenial::InterlockNotPermissive,
            })
        );
    }

    #[test]
    fn bacnet_priority_slots_are_explicitly_scoped_by_access_lease() {
        let (_, lease, _, _) = fixture();
        assert!(lease_allows_bacnet_priority(&lease, 1));
        assert!(lease_allows_bacnet_priority(&lease, 16));
        assert!(!lease_allows_bacnet_priority(&lease, 0));
        assert!(!lease_allows_bacnet_priority(&lease, 17));

        let mut restricted = lease.clone();
        restricted.allowed_bacnet_priorities.remove(&1);
        assert!(!lease_allows_bacnet_priority(&restricted, 1));
        assert!(lease_allows_bacnet_priority(&restricted, 8));
    }

    #[test]
    fn bacnet_admission_requires_explicit_priority_slot_delegation() {
        let (request, mut lease, arbitration, point) = fixture();
        lease.allowed_bacnet_priorities = [8].into_iter().collect();

        assert!(admit_bacnet_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            8,
            10
        )
        .is_ok());
        let denied = admit_bacnet_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            16,
            10,
        )
        .unwrap_err();
        assert_eq!(denied.stage, AdmissionStage::Lease);
        assert_eq!(denied.reason, AdmissionDenial::PriorityNotPermitted);
        assert_eq!(
            admit_bacnet_command(
                &request,
                None,
                &arbitration,
                &point,
                CommandPriority::Operator,
                8,
                10
            ),
            Err(AdmissionFailure {
                stage: AdmissionStage::Lease,
                reason: AdmissionDenial::LeaseMissing,
            })
        );
    }

    #[test]
    fn bacnet_relinquish_requires_explicit_priority_slot_delegation() {
        let (mut request, mut lease, arbitration, point) = fixture();
        request.operation = CommandOperation::Relinquish;
        request.value = CommandValue::Null;
        lease.operations.insert(CommandOperation::Relinquish);
        lease.allowed_bacnet_priorities = [8].into_iter().collect();

        assert!(admit_bacnet_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            8,
            10,
        )
        .is_ok());

        let denied = admit_bacnet_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            16,
            10,
        )
        .unwrap_err();
        assert_eq!(denied.stage, AdmissionStage::Lease);
        assert_eq!(denied.reason, AdmissionDenial::PriorityNotPermitted);
    }

    #[test]
    fn operator_arbitration_uses_owner_command_class_not_bacnet_priority_slot() {
        let (request, lease, mut arbitration, point) = fixture();
        arbitration.owner = Some(CommandOwner {
            command_id: "schedule-command".into(),
            principal_id: "schedule-service".into(),
            priority: CommandPriority::Schedule,
        });
        assert!(admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .is_ok());

        arbitration.owner = Some(CommandOwner {
            command_id: "safety-command".into(),
            principal_id: "safety-service".into(),
            priority: CommandPriority::Safety,
        });
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::PriorityNotPermitted,
        );
    }

    #[test]
    fn same_principal_can_continue_owned_command_but_equal_priority_cannot_take_over() {
        let (request, lease, mut arbitration, point) = fixture();
        arbitration.owner = Some(CommandOwner {
            command_id: "previous-command".into(),
            principal_id: request.principal_id.clone(),
            priority: CommandPriority::Operator,
        });
        assert!(admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .is_ok());

        arbitration.owner.as_mut().unwrap().principal_id = "another-operator".into();
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            ),
            Err(AdmissionFailure {
                stage: AdmissionStage::Arbitration,
                reason: AdmissionDenial::PriorityNotPermitted,
            })
        );
    }

    #[test]
    fn admits_only_after_lease_arbitration_and_validation() {
        let (request, lease, arbitration, point) = fixture();
        let admitted = admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .unwrap();
        assert_eq!(admitted.command_id, "cmd-001");
        assert_eq!(admitted.lease_id, "lease-001");
        assert_eq!(admitted.generation, 9);
        assert_eq!(admitted.fencing_epoch, 4);
    }

    #[test]
    fn admits_priority_array_relinquish_without_changing_point_data_type() {
        let (mut request, mut lease, arbitration, point) = fixture();
        request.operation = CommandOperation::Relinquish;
        request.value = CommandValue::Null;
        lease.operations.insert(CommandOperation::Relinquish);
        let admitted = admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .unwrap();
        assert_eq!(admitted.value, CommandValue::Null);
        assert_eq!(admitted.point_id, request.point_id);
    }

    #[test]
    fn rejects_null_value_on_write_and_scalar_value_on_relinquish() {
        let (mut request, mut lease, arbitration, point) = fixture();
        request.value = CommandValue::Null;
        let denied = admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .unwrap_err();
        assert_eq!(denied.reason, AdmissionDenial::DataTypeMismatch);
        request.operation = CommandOperation::Relinquish;
        request.value = CommandValue::Boolean(false);
        lease.operations.insert(CommandOperation::Relinquish);
        let denied = admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .unwrap_err();
        assert_eq!(denied.reason, AdmissionDenial::DataTypeMismatch);
    }

    #[test]
    fn rejects_malformed_lease_and_command_deadline_outliving_lease() {
        let (request, mut lease, arbitration, point) = fixture();
        lease.lease_id.clear();
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::LeaseMalformed
        );

        let (request, mut lease, arbitration, point) = fixture();
        lease.point_scope.clear();
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::LeaseMalformed
        );

        let (mut request, lease, arbitration, point) = fixture();
        request.deadline_ns = lease.expires_at_ns + 1;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::DeadlineExpired
        );
    }

    #[test]
    fn rejects_missing_expired_revoked_and_wrong_scope_leases() {
        let (request, mut lease, arbitration, point) = fixture();
        assert_eq!(
            admit_command(
                &request,
                None,
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::LeaseMissing
        );
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                100_000,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::LeaseExpired
        );
        lease.revoked = true;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::LeaseRevoked
        );
        lease.revoked = false;
        let mut out_of_scope_request = request.clone();
        out_of_scope_request.point_id = "ahu.return_fan.enable".into();
        assert_eq!(
            admit_command(
                &out_of_scope_request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::LeaseScopeMismatch
        );
    }

    #[test]
    fn rejects_stale_generation_epoch_and_losing_priority() {
        let (request, lease, mut arbitration, point) = fixture();
        arbitration.active_generation = 8;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::GenerationMismatch
        );
        arbitration.active_generation = 9;
        arbitration.active_fencing_epoch = 3;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::FencingEpochMismatch
        );
        arbitration.active_fencing_epoch = 4;
        arbitration.owner = Some(CommandOwner {
            command_id: "cmd-current".into(),
            principal_id: "operator-2".into(),
            priority: CommandPriority::Safety,
        });
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::PriorityNotPermitted
        );
    }

    #[test]
    fn rejects_bad_quality_stale_values_and_interlocks() {
        let (request, lease, arbitration, mut point) = fixture();
        point.quality_good = false;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::PointQualityNotGood
        );
        point.quality_good = true;
        point.fresh = false;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::PointStale
        );
        point.fresh = true;
        point.interlocks_permissive = false;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::InterlockNotPermissive
        );
    }

    #[test]
    fn rejects_read_only_type_and_out_of_range_values() {
        let (mut request, lease, arbitration, mut point) = fixture();
        point.writable = false;
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::PointReadOnly
        );
        point.writable = true;
        request.value = CommandValue::Number(120.0);
        point.data_type = PointDataType::Number;
        point.minimum = Some(0.0);
        point.maximum = Some(100.0);
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::ValueAboveMaximum
        );
        request.value = CommandValue::Number(f64::NAN);
        assert_eq!(
            admit_command(
                &request,
                Some(&lease),
                &arbitration,
                &point,
                CommandPriority::Operator,
                10,
            )
            .unwrap_err()
            .reason,
            AdmissionDenial::NonFiniteValue
        );
    }

    #[test]
    fn admission_has_no_dispatch_or_point_mutation_side_effect() {
        let (request, lease, arbitration, point) = fixture();
        let first = admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .unwrap();
        let second = admit_command(
            &request,
            Some(&lease),
            &arbitration,
            &point,
            CommandPriority::Operator,
            10,
        )
        .unwrap();
        assert_eq!(first, second);
    }
}

// ---- Command completion evidence: protocol ACK is not physical readback. ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceWriteResult {
    Ack,
    Nack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandCompletionState {
    Dispatched,
    DeviceAcked,
    DeviceRejected,
    ReadbackConfirmed,
    ReadbackMismatch,
    OutcomeUnknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadbackEvidence {
    pub value: CommandValue,
    pub source_id: String,
    pub generation: u64,
    pub sequence: u64,
    pub quality_good: bool,
    pub fresh: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionEvidenceError {
    AckBeforeDispatch,
    ReadbackBeforeDeviceAck,
    WrongSource,
    GenerationMismatch,
    InvalidSource,
    StaleSequence,
    BadQuality,
    NotFresh,
    InvalidTolerance,
    TerminalState,
}

/// Tracks protocol response separately from an independent, newer field sample.
/// This is a pure state machine; it does not dispatch or enable physical writes.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandCompletionTracker {
    pub state: CommandCompletionState,
    pub expected_value: CommandValue,
    pub expected_generation: u64,
    pub expected_source_id: String,
    pub baseline_sequence: u64,
}

impl CommandCompletionTracker {
    pub fn new(
        expected_value: CommandValue,
        expected_generation: u64,
        expected_source_id: impl Into<String>,
        baseline_sequence: u64,
    ) -> Result<Self, CompletionEvidenceError> {
        let expected_source_id = expected_source_id.into();
        if expected_generation == 0 {
            return Err(CompletionEvidenceError::GenerationMismatch);
        }
        if expected_source_id.trim().is_empty() {
            return Err(CompletionEvidenceError::InvalidSource);
        }
        Ok(Self {
            state: CommandCompletionState::Dispatched,
            expected_value,
            expected_generation,
            expected_source_id,
            baseline_sequence,
        })
    }

    /// ACK means only that the protocol write transaction was accepted.
    pub fn record_device_result(
        &mut self,
        result: DeviceWriteResult,
    ) -> Result<CommandCompletionState, CompletionEvidenceError> {
        if self.state != CommandCompletionState::Dispatched {
            return Err(CompletionEvidenceError::TerminalState);
        }
        self.state = match result {
            DeviceWriteResult::Ack => CommandCompletionState::DeviceAcked,
            DeviceWriteResult::Nack => CommandCompletionState::DeviceRejected,
        };
        Ok(self.state)
    }

    /// Only a new, correctly fenced, good and fresh field sample can confirm.
    /// A valid but different field value is an explicit mismatch, never success.
    pub fn record_readback(
        &mut self,
        evidence: ReadbackEvidence,
        numeric_tolerance: f64,
    ) -> Result<CommandCompletionState, CompletionEvidenceError> {
        if self.state != CommandCompletionState::DeviceAcked {
            return Err(CompletionEvidenceError::ReadbackBeforeDeviceAck);
        }
        if !numeric_tolerance.is_finite() || numeric_tolerance < 0.0 {
            return Err(CompletionEvidenceError::InvalidTolerance);
        }
        if evidence.source_id != self.expected_source_id {
            return Err(CompletionEvidenceError::WrongSource);
        }
        if evidence.generation != self.expected_generation {
            return Err(CompletionEvidenceError::GenerationMismatch);
        }
        if evidence.sequence <= self.baseline_sequence {
            return Err(CompletionEvidenceError::StaleSequence);
        }
        if !evidence.quality_good {
            return Err(CompletionEvidenceError::BadQuality);
        }
        if !evidence.fresh {
            return Err(CompletionEvidenceError::NotFresh);
        }

        let matches = match (self.expected_value, evidence.value) {
            (CommandValue::Number(expected), CommandValue::Number(actual)) => {
                expected.is_finite()
                    && actual.is_finite()
                    && (expected - actual).abs() <= numeric_tolerance
            }
            (expected, actual) => expected == actual,
        };
        self.state = if matches {
            CommandCompletionState::ReadbackConfirmed
        } else {
            CommandCompletionState::ReadbackMismatch
        };
        Ok(self.state)
    }

    /// A timeout after dispatch cannot prove that the device did not act.
    pub fn mark_outcome_unknown(
        &mut self,
    ) -> Result<CommandCompletionState, CompletionEvidenceError> {
        match self.state {
            CommandCompletionState::Dispatched | CommandCompletionState::DeviceAcked => {
                self.state = CommandCompletionState::OutcomeUnknown;
                Ok(self.state)
            }
            _ => Err(CompletionEvidenceError::TerminalState),
        }
    }
}

#[cfg(test)]
mod completion_evidence_tests {
    use super::*;

    fn tracker() -> CommandCompletionTracker {
        CommandCompletionTracker::new(CommandValue::Number(21.5), 7, "worker:ahu-1", 40).unwrap()
    }

    fn evidence(value: CommandValue) -> ReadbackEvidence {
        ReadbackEvidence {
            value,
            source_id: "worker:ahu-1".to_owned(),
            generation: 7,
            sequence: 41,
            quality_good: true,
            fresh: true,
        }
    }

    #[test]
    fn ack_alone_never_confirms_physical_state() {
        let mut tracker = tracker();
        assert_eq!(
            tracker
                .record_device_result(DeviceWriteResult::Ack)
                .unwrap(),
            CommandCompletionState::DeviceAcked
        );
    }

    #[test]
    fn independent_new_readback_confirms_matching_value() {
        let mut tracker = tracker();
        tracker
            .record_device_result(DeviceWriteResult::Ack)
            .unwrap();
        assert_eq!(
            tracker
                .record_readback(evidence(CommandValue::Number(21.5001)), 0.001)
                .unwrap(),
            CommandCompletionState::ReadbackConfirmed
        );
    }

    #[test]
    fn ack_without_device_change_is_readback_mismatch() {
        let mut tracker = tracker();
        tracker
            .record_device_result(DeviceWriteResult::Ack)
            .unwrap();
        assert_eq!(
            tracker
                .record_readback(evidence(CommandValue::Number(20.0)), 0.0)
                .unwrap(),
            CommandCompletionState::ReadbackMismatch
        );
    }

    #[test]
    fn stale_foreign_or_bad_samples_cannot_confirm() {
        let mut tracker = tracker();
        tracker
            .record_device_result(DeviceWriteResult::Ack)
            .unwrap();
        let mut sample = evidence(CommandValue::Number(21.5));
        sample.sequence = 40;
        assert_eq!(
            tracker.record_readback(sample, 0.0),
            Err(CompletionEvidenceError::StaleSequence)
        );
        let mut sample = evidence(CommandValue::Number(21.5));
        sample.source_id = "worker:other".to_owned();
        assert_eq!(
            tracker.record_readback(sample, 0.0),
            Err(CompletionEvidenceError::WrongSource)
        );
        let mut sample = evidence(CommandValue::Number(21.5));
        sample.generation = 6;
        assert_eq!(
            tracker.record_readback(sample, 0.0),
            Err(CompletionEvidenceError::GenerationMismatch)
        );
    }

    #[test]
    fn nack_and_unknown_outcome_never_confirm() {
        let mut rejected = tracker();
        assert_eq!(
            rejected
                .record_device_result(DeviceWriteResult::Nack)
                .unwrap(),
            CommandCompletionState::DeviceRejected
        );
        let mut unknown = tracker();
        assert_eq!(
            unknown.mark_outcome_unknown().unwrap(),
            CommandCompletionState::OutcomeUnknown
        );
    }

    #[test]
    fn bad_quality_and_non_fresh_samples_cannot_confirm() {
        let mut tracker = tracker();
        tracker
            .record_device_result(DeviceWriteResult::Ack)
            .unwrap();
        let mut sample = evidence(CommandValue::Number(21.5));
        sample.quality_good = false;
        assert_eq!(
            tracker.record_readback(sample, 0.0),
            Err(CompletionEvidenceError::BadQuality)
        );
        let mut sample = evidence(CommandValue::Number(21.5));
        sample.fresh = false;
        assert_eq!(
            tracker.record_readback(sample, 0.0),
            Err(CompletionEvidenceError::NotFresh)
        );
    }
}
