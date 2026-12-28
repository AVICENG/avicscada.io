#![allow(clippy::type_complexity, clippy::needless_lifetimes)]

//! Concrete Station-owner BACnet confirmed-service dispatcher.
//!
//! The dispatcher owns a private working copy of the Niagara-derived BACnet
//! Server model. Writes are applied to a candidate copy, authorized against
//! trusted Rust principal state, and passed with their audit events to one
//! durable transaction callback. The live model is swapped only after that
//! callback confirms the combined model + audit commit.

use crate::bacnet_device_handler_store::{
    BacnetDeviceHandlerJournalStore, BacnetDeviceHandlerStoreError,
};
use crate::station_runtime::StationHistoryError;
use avic_engineering_core::bacnet_creator_decode::BacnetCreatorNode;
use avic_engineering_core::bacnet_server_calendar::{
    BacnetCalendarDate, BacnetCalendarEntry, BacnetTime,
};
use avic_engineering_core::bacnet_server_contract::{
    BacnetExportObjectType, BacnetObjectId, BacnetServerDevice, BacnetServerValue,
};
use avic_engineering_core::bacnet_server_cov::{
    BacnetCovPropertyReference, BacnetCovSubscribeRequest, BacnetCovSubscriber,
};
use avic_engineering_core::bacnet_server_cov_publish::BacnetCovSourceSnapshot;
use avic_engineering_core::bacnet_server_device::{
    BacnetBackupRestorePhase, BacnetDeviceAuditEvent, BacnetDeviceAuthorization,
    BacnetDeviceCommunicationControlRequest, BacnetDeviceCommunicationMode,
    BacnetDeviceHandlerError, BacnetDeviceHandlerState, BacnetDeviceIntent,
    BacnetDeviceRequestContext, BacnetReinitializeOperation,
};
use avic_engineering_core::bacnet_server_file::{
    commit_write_file, prepare_write_file, read_file, BacnetFileContentSnapshot,
    BacnetFileReadRequest, BacnetFileTransferError, BacnetFileWriteCommit, BacnetFileWritePlan,
    BacnetFileWriteRequest,
};
use avic_engineering_core::bacnet_server_history::{
    BacnetHistoryError, BacnetHistoryReadRangeRequest,
};
use avic_engineering_core::bacnet_server_object_lifecycle::{
    allocate_create_object_id, delete_managed_object, ensure_create_object_id_available,
    resolve_creator_kind, validate_create_object_id_range, validate_create_object_type,
    validate_creator_initial_values, BacnetObjectLifecycleAuditEvent, BacnetObjectLifecycleError,
    BacnetObjectLifecycleOperation, BacnetObjectLifecyclePolicy, BacnetStationObjectCreatePlan,
};
use avic_engineering_core::bacnet_server_read::{
    BacnetReadPropertyAck, BacnetReadPropertyResult, BacnetReadPropertyValue, PROP_BUFFER_SIZE,
    PROP_RECORD_COUNT, PROP_TOTAL_RECORD_COUNT,
};
use avic_engineering_core::bacnet_server_service::{
    dispatch_server_service, BacnetServerServiceAck, BacnetServerServiceError,
    BacnetServerServiceRequest,
};
use avic_engineering_core::bacnet_server_write::{
    write_file_descriptor_property, BacnetFileDescriptorWriteCommit,
    BacnetFileDescriptorWriteRequest, BacnetFileWriteAuditEvent, BacnetWriteAuditEvent,
    BacnetWriteAuthorizationRequest, BacnetWritePrincipal,
};
use avic_engineering_core::transactional_engineering_store::{
    BacnetServerWriteAuditRecord, TransactionalEngineeringStore,
};
use avic_engineering_core::BlockTypeRegistry;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use zeroize::Zeroize;

use crate::bacnet_peer_registry::BacnetPeerRegistry;
use crate::bacnet_peer_registry_store::BacnetPeerRegistryStore;
use crate::bacnet_server_rpc::{
    BacnetServerRpcOutcome, BacnetServerRpcRequest, BacnetServerRpcResponse,
    BacnetServerRpcService, BACNET_SERVER_RPC_SCHEMA_VERSION,
};
use crate::command_authority::CommandAuthorityStore;
use crate::host_control_runtime::{
    HostBacnetPointWriteRequest, HostControlClientSlot, HostControlPendingRequest,
};
use crate::station_bacnet_file_store::{StationBacnetFileStore, StationBacnetFileStoreError};
use crate::station_control_service::{
    BacnetServerRpcContinuation, BacnetServerRpcDispatch, BacnetServerRpcDispatcher,
};
use crate::station_runtime::StationRuntime;
use crate::worker_ingress::TrustedWorkerIngressBinding;

fn station_point_export_value(
    point: &crate::station_runtime::PointValue,
    object_type: BacnetExportObjectType,
) -> Option<BacnetServerValue> {
    if point.quality != crate::station_runtime::PointQuality::Good {
        return None;
    }
    match object_type {
        BacnetExportObjectType::AnalogInput
        | BacnetExportObjectType::AnalogOutput
        | BacnetExportObjectType::AnalogValue => point
            .value
            .as_f64()
            .filter(|value| value.is_finite())
            .map(BacnetServerValue::Real),
        BacnetExportObjectType::BinaryInput
        | BacnetExportObjectType::BinaryOutput
        | BacnetExportObjectType::BinaryValue => {
            point.value.as_bool().map(BacnetServerValue::Boolean)
        }
        BacnetExportObjectType::MultiStateInput
        | BacnetExportObjectType::MultiStateOutput
        | BacnetExportObjectType::MultiStateValue
        | BacnetExportObjectType::PositiveIntegerValue => {
            let raw = point.value.as_u64().or_else(|| {
                point
                    .value
                    .as_f64()
                    .filter(|value| {
                        value.is_finite()
                            && value.fract() == 0.0
                            && *value >= 1.0
                            && *value <= u32::MAX as f64
                    })
                    .map(|value| value as u64)
            })?;
            let value = u32::try_from(raw).ok()?;
            (value > 0).then_some(BacnetServerValue::Unsigned(value))
        }
        BacnetExportObjectType::CharacterStringValue => point
            .value
            .as_str()
            .map(|value| BacnetServerValue::Text(value.to_owned())),
        BacnetExportObjectType::IntegerValue => {
            let raw = point.value.as_i64().or_else(|| {
                point
                    .value
                    .as_f64()
                    .filter(|value| {
                        value.is_finite()
                            && value.fract() == 0.0
                            && *value >= i32::MIN as f64
                            && *value <= i32::MAX as f64
                    })
                    .map(|value| value as i64)
            })?;
            i32::try_from(raw).ok().map(BacnetServerValue::Signed)
        }
    }
}

type PrincipalResolver = Box<
    dyn FnMut(
            &BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
        ) -> Result<BacnetWritePrincipal, String>
        + Send,
>;
type PeerAuthorizer =
    Box<dyn FnMut(&BacnetWritePrincipal, &BacnetServerRpcRequest) -> Result<(), String> + Send>;
/// Optional second-stage authorizer receives the live Supervisor binding so
/// peer grants can re-check Worker lease, Station generation and fencing epoch
/// at the point of dispatch rather than trusting a resolved principal.
type BindingPeerAuthorizer = Box<
    dyn FnMut(
            &BacnetWritePrincipal,
            &BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
            &[BacnetObjectId],
        ) -> Result<(), String>
        + Send,
>;
type WriteAuthorizer =
    Box<dyn FnMut(&BacnetWriteAuthorizationRequest) -> Result<(), String> + Send>;
type DurableModelAuditCommit =
    Box<dyn FnMut(&BacnetServerDevice, &[BacnetWriteAuditEvent]) -> Result<(), String> + Send>;
type ContextualDurableWriteCommit = Box<
    dyn FnMut(
            &str,
            &BacnetServerRpcRequest,
            &BacnetWritePrincipal,
            &BacnetServerDevice,
            &[BacnetWriteAuditEvent],
        ) -> Result<BacnetServerDevice, String>
        + Send,
>;
type ContextualDurableWriteReplayLookup = Box<
    dyn FnMut(
            &str,
            &BacnetServerRpcRequest,
            &BacnetWritePrincipal,
            &BacnetWriteAuditEvent,
        ) -> Result<Option<(BacnetServerDevice, BacnetServerWriteAuditRecord)>, String>
        + Send,
>;

struct PendingPointWriteCommit {
    /// One root dedupe key for the complete confirmed-service request.
    command_id: String,
    /// Per-item Host command IDs, physical targets and effective priorities.
    /// These are resolved only from the signed Station ProxyExt snapshots.
    item_command_ids: Vec<String>,
    host_targets: Vec<(u64, u64, u64, u64)>,
    host_priorities: Vec<u8>,
    request: BacnetServerRpcRequest,
    principal: BacnetWritePrincipal,
    /// Pre-dispatch projection used to discard candidate-only values for
    /// failed and not-yet-executed WPM elements before durable commit.
    original_device: BacnetServerDevice,
    candidate: BacnetServerDevice,
    events: Vec<BacnetWriteAuditEvent>,
}

fn bacnet_server_host_batch_can_settle(
    service: &BacnetServerRpcService,
    results: &[Result<Value, String>],
) -> bool {
    if results.is_empty() {
        return false;
    }
    match service {
        BacnetServerRpcService::WriteProperty => results.iter().all(Result::is_ok),
        BacnetServerRpcService::WritePropertyMultiple => {
            // WPM executes WriteAccessSpecifications in order. A confirmed
            // prefix may have reached the device before the first failure.
            // Keep that result vector so complete_pending can durably commit
            // only the prefix and return the protocol's indexed WPM Error PDU.
            let first_failure = results.iter().position(Result::is_err);
            match first_failure {
                None => true,
                Some(index) => {
                    index + 1 == results.len() && results[..index].iter().all(Result::is_ok)
                }
            }
        }
        _ => false,
    }
}

struct HostBacnetServerWriteContinuation {
    pending: HostControlPendingRequest,
    response: BacnetServerRpcResponse,
    failure_response: BacnetServerRpcResponse,
}

impl BacnetServerRpcContinuation for HostBacnetServerWriteContinuation {
    fn poll(
        &mut self,
        _runtime: &mut StationRuntime,
    ) -> Option<
        Result<BacnetServerRpcResponse, crate::station_control_service::StationDataPlaneError>,
    > {
        let results = match self.pending.try_wait_bacnet_point_write_batch() {
            Ok(None) => return None,
            Ok(Some(results))
                if bacnet_server_host_batch_can_settle(&self.response.service, &results) =>
            {
                results
            }
            _ => return Some(Ok(self.failure_response.clone())),
        };
        let encoded_results: Vec<Value> = results
            .into_iter()
            .map(|result| match result {
                Ok(value) => serde_json::json!({"ok": value}),
                Err(reason) => serde_json::json!({"error": reason}),
            })
            .collect();
        if encoded_results.is_empty() {
            return Some(Ok(self.failure_response.clone()));
        }
        let mut response = self.response.clone();
        let BacnetServerRpcOutcome::Ack { encoded_value } = &mut response.outcome else {
            return Some(Ok(self.failure_response.clone()));
        };
        let Some(encoded_object) = encoded_value.as_object_mut() else {
            return Some(Ok(self.failure_response.clone()));
        };
        encoded_object.insert("host_results".to_owned(), Value::Array(encoded_results));
        Some(Ok(response))
    }
}
/// Must route every point write through LEASE -> ARB -> VALID, reserve the
/// Station command ledger, dispatch to the owning (non-server) Worker, and
/// validate DEVICE_ACK plus independent Present_Value READBACK before success.
type PointWriteDispatcher = Box<
    dyn FnMut(
            &mut StationRuntime,
            &TrustedWorkerIngressBinding,
            &BacnetServerRpcRequest,
            &BacnetServerDevice,
            &[BacnetWriteAuditEvent],
            &BacnetWritePrincipal,
        ) -> Result<(), String>
        + Send,
>;
type FileWriteAuthorizer = Box<
    dyn FnMut(
            &BacnetWritePrincipal,
            &BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
            BacnetObjectId,
        ) -> Result<(), String>
        + Send,
>;
type FileSnapshotResolver =
    Box<dyn FnMut(BacnetObjectId) -> Result<BacnetFileContentSnapshot, String> + Send>;
type FileModificationClock =
    Box<dyn FnMut() -> Result<(BacnetCalendarDate, BacnetTime), String> + Send>;
type DeviceHandlerAuthorizer =
    Box<dyn FnMut(&BacnetWritePrincipal, &BacnetDeviceAuthorization) -> Result<(), String> + Send>;
type DevicePasswordVerifier =
    Box<dyn FnMut(&BacnetWritePrincipal, Option<&str>) -> Result<(), String> + Send>;
type DeviceTransitionCommitter = Box<
    dyn FnMut(
            &BacnetDeviceHandlerState,
            &BacnetDeviceAuditEvent,
            Option<BacnetDeviceIntent>,
        ) -> Result<(), String>
        + Send,
>;
type DeviceClock = Box<dyn FnMut() -> Result<u64, String> + Send>;
type ObjectLifecycleAuthorizer = Box<
    dyn FnMut(
            &BacnetWritePrincipal,
            BacnetObjectId,
            BacnetObjectLifecycleOperation,
        ) -> Result<(), String>
        + Send,
>;
type ObjectLifecycleCommitter = Box<
    dyn FnMut(&BacnetServerDevice, &BacnetObjectLifecycleAuditEvent) -> Result<(), String> + Send,
>;
/// Context-preserving Station commit contract. The principal is resolved from
/// trusted ingress, never from the APDU, and carries the Station generation
/// and lease epoch that must be fenced by the durable transaction.
type ContextualObjectLifecycleCommitter = Box<
    dyn FnMut(
            &BacnetWritePrincipal,
            &BacnetServerDevice,
            &BacnetObjectLifecycleAuditEvent,
        ) -> Result<(), String>
        + Send,
>;
type ObjectCreateAuthorizer =
    Box<dyn FnMut(&BacnetWritePrincipal, u16, Option<u32>) -> Result<(), String> + Send>;
type ObjectCreateManager = Box<
    dyn FnMut(
            &mut BacnetServerDevice,
            &BacnetWritePrincipal,
            &BacnetCreateObjectApduRequest,
            BacnetObjectLifecyclePolicy,
        ) -> Result<BacnetObjectId, BacnetObjectCreateFailure>
        + Send,
>;

struct DeviceHandlerRuntime {
    state: BacnetDeviceHandlerState,
    authorize: DeviceHandlerAuthorizer,
    verify_password: DevicePasswordVerifier,
    commit: DeviceTransitionCommitter,
    clock: DeviceClock,
    warm_restart_supported: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCreateObjectInitialValue {
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub priority: Option<u8>,
    /// Complete encoded BACnet application value, hex-encoded by the C stack
    /// decoder. A typed Station Creator must decode it for the target property.
    pub application_data_hex: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCreateObjectApduRequest {
    pub object_type: u16,
    /// None means BACnet object-type CHOICE; Some means exact object identifier.
    pub requested_instance: Option<u32>,
    pub initial_values: Vec<BacnetCreateObjectInitialValue>,
}

/// One Initial Value decoded by the Rust BACnet application-tag codec.
/// Property identity, array index and priority remain separate from the value.
#[derive(Clone, Debug, PartialEq)]
pub struct BacnetDecodedCreateObjectInitialValue {
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub priority: Option<u8>,
    pub values: Vec<avic_engineering_core::bacnet_application_value::BacnetApplicationValue>,
}

/// The element number is one-based, matching BACnet CreateObject's
/// firstFailedElementNumber response parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetCreateObjectInitialValueDecodeFailure {
    pub element_number: u32,
    pub error: avic_engineering_core::bacnet_application_value::BacnetApplicationValueDecodeError,
}

const BACNET_CREATE_OBJECT_MAX_INITIAL_VALUES: usize =
    avic_engineering_core::bacnet_creator_decode::BACNET_CREATOR_MAX_PROPERTIES;

impl BacnetCreateObjectApduRequest {
    /// Return the one-based index of a repeated PropertyValue target.
    ///
    /// BACnet CreateObject carries an ordered list of initial PropertyValues.
    /// A target is identified by property identifier and optional array index;
    /// repeating that target is ambiguous and must fail before any Creator or
    /// Station model is mutated. Different array elements remain independent.
    pub fn duplicate_initial_value_target(&self) -> Option<u32> {
        let mut targets = std::collections::BTreeSet::new();
        self.initial_values
            .iter()
            .enumerate()
            .find_map(|(index, item)| {
                let target = (item.property_id, item.array_index);
                if targets.insert(target) {
                    None
                } else {
                    Some(u32::try_from(index + 1).unwrap_or(u32::MAX))
                }
            })
    }

    /// Decode every complete application value before dispatching to a
    /// registered Station Creator. A malformed item aborts the whole request.
    pub fn decode_initial_values(
        &self,
    ) -> Result<
        Vec<BacnetDecodedCreateObjectInitialValue>,
        BacnetCreateObjectInitialValueDecodeFailure,
    > {
        // The Niagara Creator property decoder caps a constructed initial-property
        // set at 64 entries. Enforce the same bound before allocating/decoding each
        // value, and preserve BACnet's one-based failed-element numbering.
        if self.initial_values.len() > BACNET_CREATE_OBJECT_MAX_INITIAL_VALUES {
            return Err(BacnetCreateObjectInitialValueDecodeFailure {
                element_number: u32::try_from(BACNET_CREATE_OBJECT_MAX_INITIAL_VALUES + 1)
                    .unwrap_or(u32::MAX),
                error: avic_engineering_core::bacnet_application_value::BacnetApplicationValueDecodeError::TooManyValues,
            });
        }
        self.initial_values
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let element_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                let values =
                    avic_engineering_core::bacnet_application_value::decode_application_values_hex(
                        &item.application_data_hex,
                    )
                    .map_err(|error| {
                        BacnetCreateObjectInitialValueDecodeFailure {
                            element_number,
                            error,
                        }
                    })?;
                Ok(BacnetDecodedCreateObjectInitialValue {
                    property_id: item.property_id,
                    array_index: item.array_index,
                    priority: item.priority,
                    values,
                })
            })
            .collect()
    }
}

/// A typed Creator failure. The failed-element index is one-based and refers
/// to the original BACnet List of Initial Values; zero means the failure was
/// caused by the request or object model rather than an individual element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetObjectCreateFailure {
    pub error: BacnetObjectLifecycleError,
    pub first_failed_element_number: u32,
}

/// Niagara's EventEnrollment descriptor derives Event_Type from the
/// Event_Parameters CHOICE tag when property 83 is written. Decode that tag
/// independently of the order of initial values in CreateObject.
fn decode_event_enrollment_parameter_type(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<avic_engineering_core::bacnet_server_events::BacnetEventType, BacnetObjectCreateFailure>
{
    use avic_engineering_core::bacnet_server_events::BacnetEventType;

    if value.array_index.is_some() || value.priority.is_some() {
        return Err(BacnetObjectCreateFailure {
            error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
            first_failed_element_number: element_number,
        });
    }
    let root = avic_engineering_core::bacnet_creator_decode::decode_creator_values(&value.values)
        .map_err(|_| BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        first_failed_element_number: element_number,
    })?;
    let BacnetCreatorNode::Constructed { tag_number, .. } = root else {
        return Err(BacnetObjectCreateFailure {
            error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
            first_failed_element_number: element_number,
        });
    };
    match tag_number {
        0 => Ok(BacnetEventType::ChangeOfBitstring),
        1 => Ok(BacnetEventType::ChangeOfState),
        2 => Ok(BacnetEventType::ChangeOfValue),
        4 => Ok(BacnetEventType::FloatingLimit),
        5 => Ok(BacnetEventType::OutOfRange),
        8 => Ok(BacnetEventType::ChangeOfLifeSafety),
        14 => Ok(BacnetEventType::DoubleOutOfRange),
        15 => Ok(BacnetEventType::SignedOutOfRange),
        16 => Ok(BacnetEventType::UnsignedOutOfRange),
        17 => Ok(BacnetEventType::ChangeOfCharacterString),
        3 => Ok(BacnetEventType::CommandFailure),
        7 | 10 => Ok(BacnetEventType::BufferReady),
        11 => Ok(BacnetEventType::UnsignedRange),
        18 => Ok(BacnetEventType::ChangeOfStatusFlags),
        _ => Err(BacnetObjectCreateFailure {
            error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
            first_failed_element_number: element_number,
        }),
    }
}

/// Decode the raw BACnet application values after the Object Identifier and
/// registered Creator have been resolved. Property allow-list checks remain
/// in the CreateObject handler after the Creator has staged its export object.
fn decode_event_enrollment_event_parameters(
    value: &BacnetDecodedCreateObjectInitialValue,
    event_type: avic_engineering_core::bacnet_server_events::BacnetEventType,
    element_number: u32,
) -> Result<
    avic_engineering_core::bacnet_server_events::BacnetEventParameters,
    BacnetObjectCreateFailure,
> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let expected_choice = match event_type {
        BacnetEventType::ChangeOfBitstring => 0,
        BacnetEventType::ChangeOfState => 1,
        BacnetEventType::ChangeOfValue => 2,
        BacnetEventType::CommandFailure => 3,
        BacnetEventType::FloatingLimit => 4,
        BacnetEventType::ChangeOfLifeSafety => 8,
        BacnetEventType::BufferReady => 10,
        BacnetEventType::UnsignedRange => 11,
        BacnetEventType::OutOfRange => 5,
        BacnetEventType::DoubleOutOfRange => 14,
        BacnetEventType::SignedOutOfRange => 15,
        BacnetEventType::UnsignedOutOfRange => 16,
        BacnetEventType::ChangeOfCharacterString => 17,
        BacnetEventType::ChangeOfStatusFlags => 18,
        _ => return Err(invalid()),
    };
    let root = avic_engineering_core::bacnet_creator_decode::decode_creator_values(&value.values)
        .map_err(|_| invalid())?;
    let fields = match &root {
        BacnetCreatorNode::Constructed {
            tag_number,
            children,
        } if *tag_number == expected_choice
            || (event_type == BacnetEventType::BufferReady && *tag_number == 7) =>
        {
            children.as_slice()
        }
        _ => return Err(invalid()),
    };
    if event_type == BacnetEventType::ChangeOfLifeSafety {
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventDeviceObjectPropertyReference, BacnetEventParameters,
        };
        if fields.len() != 4 {
            return Err(invalid());
        }
        let decode_unsigned = |node: &BacnetCreatorNode, tag: u32| -> Option<u32> {
            match node {
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes })
                    if *tag_number == tag && !bytes.is_empty() && bytes.len() <= 4 =>
                {
                    Some(
                        bytes
                            .iter()
                            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
                    )
                }
                _ => None,
            }
        };
        let time_delay_seconds = decode_unsigned(&fields[0], 0).ok_or_else(invalid)?;
        let decode_states = |node: &BacnetCreatorNode, tag: u32| -> Option<Vec<u32>> {
            let children = match node {
                BacnetCreatorNode::Constructed {
                    tag_number,
                    children,
                } if *tag_number == tag && children.len() <= 256 => children,
                _ => return None,
            };
            children
                .iter()
                .map(|child| match child {
                    BacnetCreatorNode::Value(Value::Enumerated(value)) if *value <= 65_535 => {
                        Some(*value)
                    }
                    _ => None,
                })
                .collect()
        };
        let list_of_life_safety_alarm_values = decode_states(&fields[1], 1).ok_or_else(invalid)?;
        let list_of_alarm_values = decode_states(&fields[2], 2).ok_or_else(invalid)?;
        let reference_fields = match &fields[3] {
            BacnetCreatorNode::Constructed {
                tag_number: 3,
                children,
            } if (2..=4).contains(&children.len()) => children.as_slice(),
            _ => return Err(invalid()),
        };
        let context_unsigned = |node: &BacnetCreatorNode, tag: u32| -> Option<u32> {
            match node {
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes })
                    if *tag_number == tag && !bytes.is_empty() && bytes.len() <= 4 =>
                {
                    Some(
                        bytes
                            .iter()
                            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
                    )
                }
                _ => None,
            }
        };
        if !matches!(
            &reference_fields[0],
            BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 0, bytes })
                if bytes.len() == 4
        ) {
            return Err(invalid());
        }
        let packed_object = context_unsigned(&reference_fields[0], 0).ok_or_else(invalid)?;
        let object = BacnetObjectId {
            object_type: (packed_object >> 22) as u16,
            instance: packed_object & 0x003f_ffff,
        };
        let property_identifier = context_unsigned(&reference_fields[1], 1).ok_or_else(invalid)?;
        let mut cursor = 2usize;
        let array_index = if reference_fields.get(cursor).is_some_and(|node| {
            matches!(
                node,
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 2, .. })
            )
        }) {
            let value = context_unsigned(&reference_fields[cursor], 2).ok_or_else(invalid)?;
            cursor += 1;
            Some(value)
        } else {
            None
        };
        let device_instance = if reference_fields.get(cursor).is_some_and(|node| {
            matches!(
                node,
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 3, .. })
            )
        }) {
            let packed = context_unsigned(&reference_fields[cursor], 3).ok_or_else(invalid)?;
            if !matches!(
                &reference_fields[cursor],
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 3, bytes })
                    if bytes.len() == 4
            ) || (packed >> 22) as u16 != 8
            {
                return Err(invalid());
            }
            cursor += 1;
            Some(packed & 0x003f_ffff)
        } else {
            None
        };
        if cursor != reference_fields.len()
            || object.instance > 4_194_302
            || object.object_type
                > avic_engineering_core::bacnet_server_events::BACNET_MAX_OBJECT_TYPE
            || property_identifier
                > avic_engineering_core::bacnet_server_events::BACNET_MAX_PROPERTY_IDENTIFIER
        {
            return Err(invalid());
        }
        let parameters = BacnetEventParameters::ChangeOfLifeSafety {
            time_delay_seconds,
            list_of_life_safety_alarm_values,
            list_of_alarm_values,
            mode_property_reference: BacnetEventDeviceObjectPropertyReference {
                object,
                property_identifier,
                array_index,
                device_instance,
            },
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::UnsignedRange {
        use avic_engineering_core::bacnet_server_events::BacnetEventParameters;
        if fields.len() != 3 {
            return Err(invalid());
        }
        let decode_unsigned = |node: &BacnetCreatorNode, tag: u32| -> Option<u32> {
            match node {
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes })
                    if *tag_number == tag && !bytes.is_empty() && bytes.len() <= 4 =>
                {
                    Some(
                        bytes
                            .iter()
                            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
                    )
                }
                _ => None,
            }
        };
        let time_delay_seconds = decode_unsigned(&fields[0], 0).ok_or_else(invalid)?;
        let low_limit = decode_unsigned(&fields[1], 1).ok_or_else(invalid)?;
        let high_limit = decode_unsigned(&fields[2], 2).ok_or_else(invalid)?;
        let parameters = BacnetEventParameters::UnsignedRange {
            time_delay_seconds,
            low_limit,
            high_limit,
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::BufferReady {
        use avic_engineering_core::bacnet_server_events::BacnetEventParameters;
        if fields.len() != 2 {
            return Err(invalid());
        }
        let decode_unsigned = |node: &BacnetCreatorNode, tag: u32| -> Option<u32> {
            match node {
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes })
                    if *tag_number == tag && !bytes.is_empty() && bytes.len() <= 4 =>
                {
                    Some(
                        bytes
                            .iter()
                            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
                    )
                }
                _ => None,
            }
        };
        let notification_threshold = decode_unsigned(&fields[0], 0).ok_or_else(invalid)?;
        let previous_notification_count = decode_unsigned(&fields[1], 1).ok_or_else(invalid)?;
        let parameters = BacnetEventParameters::BufferReady {
            notification_threshold,
            previous_notification_count,
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::CommandFailure {
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventDeviceObjectPropertyReference, BacnetEventParameters,
        };
        if fields.len() != 2 {
            return Err(invalid());
        }
        let time_delay_seconds = match &fields[0] {
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 0,
                bytes,
            }) if !bytes.is_empty() && bytes.len() <= 4 => bytes
                .iter()
                .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
            _ => return Err(invalid()),
        };
        let reference_fields = match &fields[1] {
            BacnetCreatorNode::Constructed {
                tag_number: 1,
                children,
            } if (2..=4).contains(&children.len()) => children.as_slice(),
            _ => return Err(invalid()),
        };
        let context_unsigned = |node: &BacnetCreatorNode, tag: u32| -> Option<u32> {
            match node {
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes })
                    if *tag_number == tag && !bytes.is_empty() && bytes.len() <= 4 =>
                {
                    Some(
                        bytes
                            .iter()
                            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
                    )
                }
                _ => None,
            }
        };
        let packed_object = context_unsigned(&reference_fields[0], 0).ok_or_else(invalid)?;
        if !matches!(
            &reference_fields[0],
            BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 0, bytes })
                if bytes.len() == 4
        ) {
            return Err(invalid());
        }
        let object = BacnetObjectId {
            object_type: (packed_object >> 22) as u16,
            instance: packed_object & 0x003f_ffff,
        };
        if object.instance > 4_194_302
            || object.object_type
                > avic_engineering_core::bacnet_server_events::BACNET_MAX_OBJECT_TYPE
        {
            return Err(invalid());
        }
        let property_identifier = context_unsigned(&reference_fields[1], 1).ok_or_else(invalid)?;
        if property_identifier
            > avic_engineering_core::bacnet_server_events::BACNET_MAX_PROPERTY_IDENTIFIER
        {
            return Err(invalid());
        }
        let mut cursor = 2usize;
        let array_index = if reference_fields.get(cursor).is_some_and(|node| {
            matches!(
                node,
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 2, .. })
            )
        }) {
            let value = context_unsigned(&reference_fields[cursor], 2).ok_or_else(invalid)?;
            cursor += 1;
            Some(value)
        } else {
            None
        };
        let device_instance = if reference_fields.get(cursor).is_some_and(|node| {
            matches!(
                node,
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 3, .. })
            )
        }) {
            let packed = context_unsigned(&reference_fields[cursor], 3).ok_or_else(invalid)?;
            if !matches!(
                &reference_fields[cursor],
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 3, bytes })
                    if bytes.len() == 4
            ) || (packed >> 22) as u16 != 8
            {
                return Err(invalid());
            }
            cursor += 1;
            Some(packed & 0x003f_ffff)
        } else {
            None
        };
        if cursor != reference_fields.len() {
            return Err(invalid());
        }
        let parameters = BacnetEventParameters::CommandFailure {
            time_delay_seconds,
            feedback_property_reference: BacnetEventDeviceObjectPropertyReference {
                object,
                property_identifier,
                array_index,
                device_instance,
            },
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::ChangeOfCharacterString {
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventCharacterStringValue, BacnetEventParameters,
        };
        if fields.len() != 2 {
            return Err(invalid());
        }
        let time_delay_seconds = match &fields[0] {
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 0,
                bytes,
            }) if !bytes.is_empty() && bytes.len() <= 4 => bytes
                .iter()
                .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
            _ => return Err(invalid()),
        };
        let alarm_nodes = match &fields[1] {
            BacnetCreatorNode::Constructed {
                tag_number: 1,
                children,
            } if children.len() <= 256 => children,
            _ => return Err(invalid()),
        };
        let mut alarm_values = Vec::with_capacity(alarm_nodes.len());
        for node in alarm_nodes {
            match node {
                BacnetCreatorNode::Value(Value::CharacterString { encoding, bytes })
                    if bytes.len() <= 4096 =>
                {
                    alarm_values.push(BacnetEventCharacterStringValue {
                        encoding: *encoding,
                        bytes: bytes.clone(),
                    });
                }
                _ => return Err(invalid()),
            }
        }
        let parameters = BacnetEventParameters::ChangeOfCharacterString {
            time_delay_seconds,
            alarm_values,
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::ChangeOfStatusFlags {
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventBitStringValue, BacnetEventParameters,
        };
        if fields.len() != 2 {
            return Err(invalid());
        }
        let time_delay_seconds = match &fields[0] {
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 0,
                bytes,
            }) if !bytes.is_empty() && bytes.len() <= 4 => bytes
                .iter()
                .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
            _ => return Err(invalid()),
        };
        let selected_flags = match &fields[1] {
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 1,
                bytes,
            }) if bytes.len() == 2 && bytes[0] == 4 && bytes[1] & 0x0f == 0 => {
                BacnetEventBitStringValue {
                    unused_bits: bytes[0],
                    bytes: bytes[1..].to_vec(),
                }
            }
            _ => return Err(invalid()),
        };
        let parameters = BacnetEventParameters::ChangeOfStatusFlags {
            time_delay_seconds,
            selected_flags,
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::ChangeOfBitstring {
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventBitStringValue, BacnetEventParameters,
        };
        if fields.len() != 3 {
            return Err(invalid());
        }
        let time_delay_seconds = match &fields[0] {
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 0,
                bytes,
            }) if !bytes.is_empty() && bytes.len() <= 4 => bytes
                .iter()
                .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
            _ => return Err(invalid()),
        };
        let decode_bitstring = |node: &BacnetCreatorNode| match node {
            BacnetCreatorNode::Value(Value::BitString { unused_bits, bytes })
                if *unused_bits <= 7 && (!bytes.is_empty() || *unused_bits == 0) =>
            {
                Some((*unused_bits, bytes.clone()))
            }
            _ => None,
        };
        let (bitmask_unused_bits, bitmask) = decode_bitstring(&fields[1]).ok_or_else(invalid)?;
        let list_nodes = match &fields[2] {
            BacnetCreatorNode::Constructed {
                tag_number: 2,
                children,
            } if children.len() <= 256 => children,
            _ => return Err(invalid()),
        };
        let mut list_of_bitstring_values = Vec::with_capacity(list_nodes.len());
        for node in list_nodes {
            let (unused_bits, bytes) = decode_bitstring(node).ok_or_else(invalid)?;
            list_of_bitstring_values.push(BacnetEventBitStringValue { unused_bits, bytes });
        }
        let parameters = BacnetEventParameters::ChangeOfBitstring {
            time_delay_seconds,
            bitmask_unused_bits,
            bitmask,
            list_of_bitstring_values,
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::ChangeOfState {
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventPropertyState, BacnetEventPropertyStateValue,
        };
        if fields.len() != 2 {
            return Err(invalid());
        }
        let time_delay_seconds = match &fields[0] {
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 0,
                bytes,
            }) if !bytes.is_empty() && bytes.len() <= 4 => bytes
                .iter()
                .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
            _ => return Err(invalid()),
        };
        let state_nodes = match &fields[1] {
            BacnetCreatorNode::Constructed {
                tag_number: 1,
                children,
            } if children.len() <= 256 => children,
            _ => return Err(invalid()),
        };
        let mut property_states = Vec::with_capacity(state_nodes.len());
        let mut seen_choices = std::collections::BTreeSet::new();
        for state in state_nodes {
            let (choice, bytes) = match state {
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes })
                    if *tag_number <= 40 =>
                {
                    (*tag_number, bytes.as_slice())
                }
                _ => return Err(invalid()),
            };
            // BACnet PropertyStates is a CHOICE list. Repeating the same
            // alternative is malformed and must not silently create an
            // ambiguous Event_Enrollment descriptor.
            if !seen_choices.insert(choice) {
                return Err(invalid());
            }
            let value = if choice == 0 {
                match bytes {
                    [0] => BacnetEventPropertyStateValue::Boolean(false),
                    [1] => BacnetEventPropertyStateValue::Boolean(true),
                    _ => return Err(invalid()),
                }
            } else {
                if bytes.is_empty() || bytes.len() > 4 {
                    return Err(invalid());
                }
                let raw = bytes
                    .iter()
                    .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte));
                if choice == 11 {
                    BacnetEventPropertyStateValue::Unsigned(u64::from(raw))
                } else {
                    BacnetEventPropertyStateValue::Enumerated(raw)
                }
            };
            property_states.push(BacnetEventPropertyState { choice, value });
        }
        let parameters = BacnetEventParameters::ChangeOfState {
            time_delay_seconds,
            monitored_states: Vec::new(),
            property_states,
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    if event_type == BacnetEventType::ChangeOfValue {
        if fields.len() != 2 {
            return Err(invalid());
        }
        let time_delay = match &fields[0] {
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 0,
                bytes,
            }) if !bytes.is_empty() && bytes.len() <= 4 => bytes
                .iter()
                .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)),
            _ => return Err(invalid()),
        };
        let criterion = match &fields[1] {
            BacnetCreatorNode::Constructed {
                tag_number: 1,
                children,
            } if children.len() == 1 => &children[0],
            _ => return Err(invalid()),
        };
        let parameters = match criterion {
            // Niagara COV criterion 0 is a BACnet BitString (unused-bits
            // octet followed by packed bits); criterion 1 is a context REAL.
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 0,
                bytes,
            }) if !bytes.is_empty() => {
                let unused_bits = bytes[0];
                if unused_bits > 7 {
                    return Err(invalid());
                }
                BacnetEventParameters::ChangeOfValueBitmask {
                    time_delay_seconds: time_delay,
                    unused_bits,
                    bitmask: bytes[1..].to_vec(),
                }
            }
            BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 1,
                bytes,
            }) if bytes.len() == 4 => {
                let raw: [u8; 4] = bytes.as_slice().try_into().map_err(|_| invalid())?;
                let increment = f64::from(f32::from_bits(u32::from_be_bytes(raw)));
                BacnetEventParameters::ChangeOfValue {
                    time_delay_seconds: time_delay,
                    increment,
                }
            }
            _ => return Err(invalid()),
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    // FloatingLimit has five top-level fields (delay, reference, low, high, deadband);
    // the remaining legacy event forms decoded below use four.
    if event_type != BacnetEventType::FloatingLimit && fields.len() != 4 {
        return Err(invalid());
    }
    fn primitive_bytes<'a>(
        node: &'a BacnetCreatorNode,
        tag: u32,
        element_number: u32,
    ) -> Result<&'a [u8], BacnetObjectCreateFailure> {
        match node {
            BacnetCreatorNode::Value(
                avic_engineering_core::bacnet_application_value::BacnetApplicationValue::ContextPrimitive {
                    tag_number,
                    bytes,
                },
            ) if *tag_number == tag =>
            {
                Ok(bytes)
            }
            _ => Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                first_failed_element_number: element_number,
            }),
        }
    }
    if event_type == BacnetEventType::FloatingLimit {
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventDeviceObjectPropertyReference, BacnetEventParameters,
            BACNET_MAX_OBJECT_INSTANCE, BACNET_MAX_PROPERTY_IDENTIFIER,
        };
        if fields.len() != 5 {
            return Err(invalid());
        }
        let time_delay_seconds = unsigned(
            primitive_bytes(&fields[0], 0, element_number)?,
            element_number,
        )?;
        let reference_fields = match &fields[1] {
            BacnetCreatorNode::Constructed {
                tag_number: 1,
                children,
            } if (2..=4).contains(&children.len()) => children.as_slice(),
            _ => return Err(invalid()),
        };
        let object_bytes = primitive_bytes(&reference_fields[0], 0, element_number)?;
        if object_bytes.len() != 4 {
            return Err(invalid());
        }
        let packed_object = unsigned(object_bytes, element_number)?;
        let object = BacnetObjectId {
            object_type: (packed_object >> 22) as u16,
            instance: packed_object & 0x003f_ffff,
        };
        if object.instance > BACNET_MAX_OBJECT_INSTANCE {
            return Err(invalid());
        }
        let property_identifier = unsigned(
            primitive_bytes(&reference_fields[1], 1, element_number)?,
            element_number,
        )?;
        if property_identifier > BACNET_MAX_PROPERTY_IDENTIFIER {
            return Err(invalid());
        }
        let mut reference_cursor = 2usize;
        let array_index = if reference_fields.get(reference_cursor).is_some_and(|node| {
            matches!(
                node,
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 2, .. })
            )
        }) {
            let decoded = unsigned(
                primitive_bytes(&reference_fields[reference_cursor], 2, element_number)?,
                element_number,
            )?;
            reference_cursor += 1;
            Some(decoded)
        } else {
            None
        };
        let device_instance = if reference_fields.get(reference_cursor).is_some_and(|node| {
            matches!(
                node,
                BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 3, .. })
            )
        }) {
            let bytes = primitive_bytes(&reference_fields[reference_cursor], 3, element_number)?;
            if bytes.len() != 4 {
                return Err(invalid());
            }
            let packed_device = unsigned(bytes, element_number)?;
            let device_type = (packed_device >> 22) as u16;
            let instance = packed_device & 0x003f_ffff;
            if device_type != 8 || instance > BACNET_MAX_OBJECT_INSTANCE {
                return Err(invalid());
            }
            reference_cursor += 1;
            Some(instance)
        } else {
            None
        };
        if reference_cursor != reference_fields.len() {
            return Err(invalid());
        }
        fn real32(bytes: &[u8], element_number: u32) -> Result<f64, BacnetObjectCreateFailure> {
            let raw: [u8; 4] = bytes.try_into().map_err(|_| BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                first_failed_element_number: element_number,
            })?;
            let value = f64::from(f32::from_bits(u32::from_be_bytes(raw)));
            if value.is_finite() {
                Ok(value)
            } else {
                Err(BacnetObjectCreateFailure {
                    error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                    first_failed_element_number: element_number,
                })
            }
        }
        let parameters = BacnetEventParameters::FloatingLimitSetpoint {
            time_delay_seconds,
            setpoint_reference: BacnetEventDeviceObjectPropertyReference {
                object,
                property_identifier,
                array_index,
                device_instance,
            },
            low_diff_limit: real32(
                primitive_bytes(&fields[2], 2, element_number)?,
                element_number,
            )?,
            high_diff_limit: real32(
                primitive_bytes(&fields[3], 3, element_number)?,
                element_number,
            )?,
            deadband: real32(
                primitive_bytes(&fields[4], 4, element_number)?,
                element_number,
            )?,
        };
        parameters.validate_for(event_type).map_err(|_| invalid())?;
        return Ok(parameters);
    }
    fn unsigned(bytes: &[u8], element_number: u32) -> Result<u32, BacnetObjectCreateFailure> {
        if bytes.is_empty() || bytes.len() > 4 {
            return Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                first_failed_element_number: element_number,
            });
        }
        Ok(bytes
            .iter()
            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte)))
    }
    fn signed(bytes: &[u8], element_number: u32) -> Result<i32, BacnetObjectCreateFailure> {
        if bytes.is_empty() || bytes.len() > 4 {
            return Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                first_failed_element_number: element_number,
            });
        }
        let mut raw = bytes
            .iter()
            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte));
        if bytes[0] & 0x80 != 0 && bytes.len() < 4 {
            raw |= u32::MAX << (bytes.len() * 8);
        }
        Ok(raw as i32)
    }
    fn double(bytes: &[u8], element_number: u32) -> Result<f64, BacnetObjectCreateFailure> {
        let raw: [u8; 8] = bytes.try_into().map_err(|_| BacnetObjectCreateFailure {
            error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
            first_failed_element_number: element_number,
        })?;
        let decoded = f64::from_bits(u64::from_be_bytes(raw));
        if decoded.is_finite() {
            Ok(decoded)
        } else {
            Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                first_failed_element_number: element_number,
            })
        }
    }

    // Niagara BBacnetEventParameter.readAsn reads all four alternatives in
    // this order: timeDelay, lowLimit, highLimit, deadband. The numeric
    // encoding depends on the CHOICE arm: REAL64, signed integer, or unsigned.
    let time_delay_seconds = unsigned(
        primitive_bytes(&fields[0], 0, element_number)?,
        element_number,
    )?;
    let low_bytes = primitive_bytes(&fields[1], 1, element_number)?;
    let high_bytes = primitive_bytes(&fields[2], 2, element_number)?;
    let deadband_bytes = primitive_bytes(&fields[3], 3, element_number)?;
    let (low_limit, high_limit, deadband) = match event_type {
        BacnetEventType::OutOfRange | BacnetEventType::DoubleOutOfRange => (
            double(low_bytes, element_number)?,
            double(high_bytes, element_number)?,
            double(deadband_bytes, element_number)?,
        ),
        BacnetEventType::SignedOutOfRange => (
            f64::from(signed(low_bytes, element_number)?),
            f64::from(signed(high_bytes, element_number)?),
            f64::from(signed(deadband_bytes, element_number)?),
        ),
        BacnetEventType::UnsignedOutOfRange => (
            f64::from(unsigned(low_bytes, element_number)?),
            f64::from(unsigned(high_bytes, element_number)?),
            f64::from(unsigned(deadband_bytes, element_number)?),
        ),
        _ => return Err(invalid()),
    };
    let parameters = BacnetEventParameters::OutOfRange {
        time_delay_seconds,
        low_limit,
        high_limit,
        deadband,
    };
    parameters.validate_for(event_type).map_err(|_| invalid())?;
    Ok(parameters)
}

fn decode_event_enrollment_event_type(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<avic_engineering_core::bacnet_server_events::BacnetEventType, BacnetObjectCreateFailure>
{
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_events::BacnetEventType as EventType;

    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let [Value::Enumerated(event_type)] = value.values.as_slice() else {
        return Err(invalid());
    };
    match *event_type {
        // Supported Event_Parameter alternatives have typed Station models
        // and preserve their Niagara wire fields. Unsupported alternatives
        // remain fail-closed; do not discard fields.
        0 => Ok(EventType::ChangeOfBitstring),
        1 => Ok(EventType::ChangeOfState),
        2 => Ok(EventType::ChangeOfValue),
        3 => Ok(EventType::CommandFailure),
        4 => Ok(EventType::FloatingLimit),
        8 => Ok(EventType::ChangeOfLifeSafety),
        10 => Ok(EventType::BufferReady),
        11 => Ok(EventType::UnsignedRange),
        5 => Ok(EventType::OutOfRange),
        // Niagara serializes these three as the same four-field
        // timeDelay/lowLimit/highLimit/deadband shape as OutOfRange.
        // The Station model preserves that shape without coercion.
        14 => Ok(EventType::DoubleOutOfRange),
        15 => Ok(EventType::SignedOutOfRange),
        16 => Ok(EventType::UnsignedOutOfRange),
        17 => Ok(EventType::ChangeOfCharacterString),
        18 => Ok(EventType::ChangeOfStatusFlags),
        _ => Err(invalid()),
    }
}

fn decode_event_enrollment_notify_type(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<avic_engineering_core::bacnet_server_events::BacnetNotifyType, BacnetObjectCreateFailure>
{
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_events::BacnetNotifyType;

    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let [Value::Enumerated(notify_type)] = value.values.as_slice() else {
        return Err(invalid());
    };
    match *notify_type {
        0 => Ok(BacnetNotifyType::Alarm),
        1 => Ok(BacnetNotifyType::Event),
        2 => Ok(BacnetNotifyType::AckNotification),
        _ => Err(invalid()),
    }
}

fn decode_event_enrollment_transition_mask(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<u8, BacnetObjectCreateFailure> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let [Value::BitString {
        unused_bits: 5,
        bytes,
    }] = value.values.as_slice()
    else {
        return Err(invalid());
    };
    if bytes.len() != 1 || bytes[0] & 0x1f != 0 {
        return Err(invalid());
    }
    Ok(u8::from(bytes[0] & 0x80 != 0)
        | (u8::from(bytes[0] & 0x40 != 0) << 1)
        | (u8::from(bytes[0] & 0x20 != 0) << 2))
}

fn decode_event_enrollment_notification_class(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<BacnetObjectId, BacnetObjectCreateFailure> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let [Value::ObjectIdentifier {
        object_type: 15,
        instance,
    }] = value.values.as_slice()
    else {
        return Err(invalid());
    };
    if *instance > 4_194_302 {
        return Err(invalid());
    }
    Ok(BacnetObjectId {
        object_type: 15,
        instance: *instance,
    })
}

/// Decode Niagara BBacnetDeviceObjectPropertyReference (EventEnrollment
/// property 78). Its ASN.1 sequence is context 0 ObjectIdentifier, context 1
/// property enumerated, optional context 2 array index, optional context 3
/// Device ObjectIdentifier. Niagara writes these fields in that order.
fn decode_event_enrollment_object_property_reference(
    value: &BacnetDecodedCreateObjectInitialValue,
    expected_device_instance: u32,
    element_number: u32,
) -> Result<
    (
        BacnetObjectId,
        avic_engineering_core::bacnet_server_events::BacnetEventPropertyReference,
    ),
    BacnetObjectCreateFailure,
> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_events::{
        BacnetEventPropertyReference, BACNET_MAX_PROPERTY_IDENTIFIER,
    };

    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let root = avic_engineering_core::bacnet_creator_decode::decode_creator_values(&value.values)
        .map_err(|_| invalid())?;
    let fields = match &root {
        BacnetCreatorNode::Constructed {
            tag_number: u32::MAX,
            children,
        } => children.as_slice(),
        _ => return Err(invalid()),
    };
    if !(2..=4).contains(&fields.len()) {
        return Err(invalid());
    }

    fn context_bytes<'a>(
        node: &'a BacnetCreatorNode,
        tag: u32,
        element_number: u32,
    ) -> Result<&'a [u8], BacnetObjectCreateFailure> {
        match node {
            BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number, bytes })
                if *tag_number == tag && !bytes.is_empty() && bytes.len() <= 4 =>
            {
                Ok(bytes)
            }
            _ => Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                first_failed_element_number: element_number,
            }),
        }
    }
    let decode_unsigned = |bytes: &[u8]| -> u32 {
        bytes
            .iter()
            .fold(0u32, |value, byte| (value << 8) | u32::from(*byte))
    };
    let object_bytes = context_bytes(&fields[0], 0, element_number)?;
    if object_bytes.len() != 4 {
        return Err(invalid());
    }
    let packed_object = decode_unsigned(object_bytes);
    let monitored_object = BacnetObjectId {
        object_type: (packed_object >> 22) as u16,
        instance: packed_object & 0x003f_ffff,
    };
    if monitored_object.instance > 4_194_302 {
        return Err(invalid());
    }

    let property_bytes = context_bytes(&fields[1], 1, element_number)?;
    let property_identifier = decode_unsigned(property_bytes);
    if property_identifier > BACNET_MAX_PROPERTY_IDENTIFIER {
        return Err(invalid());
    }

    let mut cursor = 2usize;
    let array_index = if fields.get(cursor).is_some_and(|node| {
        matches!(
            node,
            BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 2, .. })
        )
    }) {
        let bytes = context_bytes(&fields[cursor], 2, element_number)?;
        cursor += 1;
        Some(decode_unsigned(bytes))
    } else {
        None
    };
    if fields.get(cursor).is_some_and(|node| {
        matches!(
            node,
            BacnetCreatorNode::Value(Value::ContextPrimitive { tag_number: 3, .. })
        )
    }) {
        let bytes = context_bytes(&fields[cursor], 3, element_number)?;
        if bytes.len() != 4 {
            return Err(invalid());
        }
        let packed_device = decode_unsigned(bytes);
        let device_type = (packed_device >> 22) as u16;
        let device_instance = packed_device & 0x003f_ffff;
        // Device_Object_Property_Reference may carry an explicit Device
        // identifier. It must agree with the owning Niagara Device; silently
        // dropping a cross-device reference would change its meaning.
        if device_type != 8 || device_instance != expected_device_instance {
            return Err(invalid());
        }
        cursor += 1;
    }
    if cursor != fields.len() {
        return Err(invalid());
    }

    Ok((
        monitored_object,
        BacnetEventPropertyReference {
            property_identifier,
            array_index,
        },
    ))
}

fn decode_notification_class_priorities(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<[u8; 3], BacnetObjectCreateFailure> {
    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let [avic_engineering_core::bacnet_application_value::BacnetApplicationValue::Unsigned(
        offnormal,
    ), avic_engineering_core::bacnet_application_value::BacnetApplicationValue::Unsigned(fault), avic_engineering_core::bacnet_application_value::BacnetApplicationValue::Unsigned(normal)] =
        value.values.as_slice()
    else {
        return Err(invalid());
    };
    Ok([
        u8::try_from(*offnormal).map_err(|_| invalid())?,
        u8::try_from(*fault).map_err(|_| invalid())?,
        u8::try_from(*normal).map_err(|_| invalid())?,
    ])
}

fn decode_notification_class_recipients(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<
    Vec<avic_engineering_core::bacnet_server_events::BacnetNotificationRecipient>,
    BacnetObjectCreateFailure,
> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_events::BacnetNotificationRecipient;
    use std::collections::BTreeSet;

    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let root = avic_engineering_core::bacnet_creator_decode::decode_creator_values(&value.values)
        .map_err(|_| invalid())?;
    let nodes = match &root {
        // The property decoder retains the outer BACnet Recipient_List
        // context wrapper (tag 0). Niagara's sequence-of reader consumes its
        // children; an empty wrapper is therefore a valid empty list.
        BacnetCreatorNode::Constructed {
            tag_number: 0,
            children,
        }
        | BacnetCreatorNode::Constructed {
            tag_number: u32::MAX,
            children,
        } => children.as_slice(),
        _ => std::slice::from_ref(&root),
    };
    // Niagara encodes Recipient_List as a sequence of BBacnetDestination
    // values. Each destination has seven ordered fields; malformed sequences
    // must not be silently converted into an empty recipient list.
    // Niagara's Recipient_List writer accepts an empty list: its
    // destination loop simply performs zero iterations. Preserve that
    // valid configuration instead of treating it as a malformed descriptor.
    if nodes.len() % 7 != 0 || nodes.len() / 7 > 256 {
        return Err(invalid());
    }

    let mut recipients = Vec::with_capacity(nodes.len() / 7);
    let mut identities = BTreeSet::new();
    for fields in nodes.chunks_exact(7) {
        let decoded_fields = fields
            .iter()
            .map(|node| node.as_primitive().map_err(|_| invalid()))
            .collect::<Result<Vec<_>, _>>()?;
        let [Value::BitString {
            unused_bits: 1,
            bytes: days,
        }, Value::Time([start_hour, start_minute, start_second, start_hundredth]), Value::Time([end_hour, end_minute, end_second, end_hundredth]), Value::ObjectIdentifier {
            object_type: 8,
            instance: device_instance,
        }, Value::Unsigned(process_identifier), Value::Boolean(issue_confirmed_notifications), Value::BitString {
            unused_bits: 5,
            bytes: transitions,
        }] = decoded_fields.as_slice()
        else {
            // Niagara also permits the address CHOICE. The current Station
            // recipient model is device-instance scoped, so address CHOICE is
            // explicitly rejected rather than rewritten or dropped.
            return Err(invalid());
        };
        if days.len() != 1
            || days[0] & 0x01 != 0
            || transitions.len() != 1
            || transitions[0] & 0x1f != 0
            || *start_hour > 23
            || *start_minute > 59
            || *start_second != 0
            || *start_hundredth != 0
            || *end_hour > 23
            || *end_minute > 59
            || *end_second != 0
            || *end_hundredth != 0
        {
            // Station currently stores minute precision. Preserve semantics
            // by rejecting Niagara seconds/hundredths instead of truncating.
            return Err(invalid());
        }
        let mut valid_days_mask = 0u8;
        for day in 0..7 {
            if days[0] & (0x80 >> day) != 0 {
                valid_days_mask |= 1 << day;
            }
        }
        let transitions_mask = u8::from(transitions[0] & 0x80 != 0)
            | (u8::from(transitions[0] & 0x40 != 0) << 1)
            | (u8::from(transitions[0] & 0x20 != 0) << 2);
        let recipient = BacnetNotificationRecipient {
            device_instance: *device_instance,
            process_identifier: u32::try_from(*process_identifier).map_err(|_| invalid())?,
            valid_days_mask,
            from_minutes: u16::from(*start_hour) * 60 + u16::from(*start_minute),
            to_minutes: u16::from(*end_hour) * 60 + u16::from(*end_minute),
            transitions_mask,
            issue_confirmed_notifications: *issue_confirmed_notifications,
        };
        recipient.validate().map_err(|_| invalid())?;
        if !identities.insert((recipient.device_instance, recipient.process_identifier)) {
            return Err(invalid());
        }
        recipients.push(recipient);
    }
    Ok(recipients)
}

fn decode_notification_class_ack_required(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<u8, BacnetObjectCreateFailure> {
    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let [avic_engineering_core::bacnet_application_value::BacnetApplicationValue::BitString {
        unused_bits: 5,
        bytes,
    }] = value.values.as_slice()
    else {
        return Err(invalid());
    };
    if bytes.len() != 1 {
        return Err(invalid());
    }
    Ok(u8::from(bytes[0] & 0x80 != 0)
        | (u8::from(bytes[0] & 0x40 != 0) << 1)
        | (u8::from(bytes[0] & 0x20 != 0) << 2))
}

fn decode_calendar_date(
    value: &avic_engineering_core::bacnet_application_value::BacnetApplicationValue,
) -> Option<BacnetCalendarDate> {
    let avic_engineering_core::bacnet_application_value::BacnetApplicationValue::Date(
        [year, month, day, weekday],
    ) = value
    else {
        return None;
    };
    Some(BacnetCalendarDate {
        year: *year,
        month: *month,
        day: *day,
        weekday: *weekday,
    })
}

fn decode_calendar_entry(node: &BacnetCreatorNode) -> Option<BacnetCalendarEntry> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

    let entry = match node {
        BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 0,
            bytes,
        }) if bytes.len() == 4 => BacnetCalendarEntry::Date {
            date: BacnetCalendarDate {
                year: bytes[0],
                month: bytes[1],
                day: bytes[2],
                weekday: bytes[3],
            },
        },
        BacnetCreatorNode::Constructed {
            tag_number: 1,
            children,
        } if children.len() == 2 => {
            let start = match &children[0] {
                BacnetCreatorNode::Value(value) => decode_calendar_date(value)?,
                _ => return None,
            };
            let end = match &children[1] {
                BacnetCreatorNode::Value(value) => decode_calendar_date(value)?,
                _ => return None,
            };
            BacnetCalendarEntry::DateRange { start, end }
        }
        BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 2,
            bytes,
        }) if bytes.len() == 3 => BacnetCalendarEntry::WeekNDay {
            month: bytes[0],
            week: bytes[1],
            weekday: bytes[2],
        },
        _ => return None,
    };
    entry.validate().ok()?;
    Some(entry)
}

/// Decode BACnet Calendar.Date_List using the three CalendarEntry CHOICE
/// alternatives from the BACnet ASN.1 model. The outer synthetic node is
/// emitted only when the property contains multiple list elements.
fn decode_calendar_date_list(
    value: &BacnetDecodedCreateObjectInitialValue,
    element_number: u32,
) -> Result<Vec<BacnetCalendarEntry>, BacnetObjectCreateFailure> {
    let invalid = || BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::CalendarInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    if value.array_index.is_some() || value.priority.is_some() {
        return Err(invalid());
    }
    let root = avic_engineering_core::bacnet_creator_decode::decode_creator_values(&value.values)
        .map_err(|_| invalid())?;
    let nodes = match &root {
        BacnetCreatorNode::Constructed {
            tag_number: u32::MAX,
            children,
        } => children.as_slice(),
        _ => std::slice::from_ref(&root),
    };
    if nodes.is_empty() || nodes.len() > 4096 {
        return Err(invalid());
    }
    let mut entries = Vec::with_capacity(nodes.len());
    for node in nodes {
        entries.push(decode_calendar_entry(node).ok_or_else(invalid)?);
    }
    Ok(entries)
}

fn schedule_creator_nodes(
    values: &[avic_engineering_core::bacnet_application_value::BacnetApplicationValue],
) -> Result<Vec<BacnetCreatorNode>, ()> {
    let root = avic_engineering_core::bacnet_creator_decode::decode_creator_values(values)
        .map_err(|_| ())?;
    Ok(match root {
        BacnetCreatorNode::Constructed {
            tag_number: u32::MAX,
            children,
        } => children,
        node => vec![node],
    })
}

fn schedule_date_from_node(
    node: &BacnetCreatorNode,
) -> Option<avic_engineering_core::bacnet_server_schedule::ScheduleDate> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    let BacnetCreatorNode::Value(Value::Date([year, month, day, _])) = node else {
        return None;
    };
    let date = avic_engineering_core::bacnet_server_schedule::ScheduleDate {
        year: 1900 + u16::from(*year),
        month: *month,
        day: *day,
    };
    date.validate().ok()?;
    Some(date)
}

fn schedule_value_from_node(
    node: &BacnetCreatorNode,
    expected: avic_engineering_core::bacnet_server_schedule::ScheduleValueType,
) -> Option<avic_engineering_core::bacnet_server_schedule::ScheduleValue> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_schedule::{ScheduleValue, ScheduleValueType};
    let value = match node {
        BacnetCreatorNode::Value(Value::Null) => ScheduleValue::Null,
        BacnetCreatorNode::Value(Value::Boolean(value)) => ScheduleValue::Boolean(*value),
        BacnetCreatorNode::Value(Value::Enumerated(value))
            if expected == ScheduleValueType::Boolean && *value <= 1 =>
        {
            ScheduleValue::Boolean(*value == 1)
        }
        BacnetCreatorNode::Value(Value::Unsigned(value)) => {
            let value = u32::try_from(*value).ok()?;
            if expected == ScheduleValueType::Enumerated {
                ScheduleValue::Enumerated(value)
            } else {
                ScheduleValue::Unsigned(value)
            }
        }
        BacnetCreatorNode::Value(Value::Signed(value)) => {
            let value = i32::try_from(*value).ok()?;
            ScheduleValue::Signed(value)
        }
        BacnetCreatorNode::Value(Value::Real(value)) => ScheduleValue::Real(f64::from(*value)),
        // Niagara ScheduleSupport0.decodeTimeValueNumeric accepts REAL (tag 4),
        // not DOUBLE (tag 5), even though its Creator type inference maps both
        // tags to NumericSchedule. Preserve that two-stage contract.
        BacnetCreatorNode::Value(Value::Double(_)) => return None,
        BacnetCreatorNode::Value(Value::Enumerated(value)) => ScheduleValue::Enumerated(*value),
        BacnetCreatorNode::Value(Value::CharacterString { encoding, bytes })
            if *encoding == 0 || *encoding == 5 =>
        {
            let value = if *encoding == 0 {
                if !bytes.is_ascii() {
                    return None;
                }
                std::str::from_utf8(bytes).ok()?.to_owned()
            } else {
                String::from_utf8(bytes.clone()).ok()?
            };
            ScheduleValue::String(value)
        }
        _ => return None,
    };
    value.matches(expected).then_some(value)
}

fn schedule_daily_from_node(
    node: &BacnetCreatorNode,
    expected: avic_engineering_core::bacnet_server_schedule::ScheduleValueType,
) -> Option<avic_engineering_core::bacnet_server_schedule::BacnetScheduleWireDailyProgram> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_schedule::{
        BacnetScheduleTime, BacnetScheduleWireDailyProgram, BacnetScheduleWireTimeValue,
    };
    let BacnetCreatorNode::Constructed { children, .. } = node else {
        return None;
    };
    if children.len() % 2 != 0 || children.len() / 2 > 48 {
        return None;
    }
    let mut entries = Vec::with_capacity(children.len() / 2);
    for pair in children.chunks_exact(2) {
        let BacnetCreatorNode::Value(Value::Time([hour, minute, second, hundredths])) = &pair[0]
        else {
            return None;
        };
        let time = BacnetScheduleTime {
            hour: *hour,
            minute: *minute,
            second: *second,
            hundredths: *hundredths,
            unspecified: [*hour, *minute, *second, *hundredths] == [255; 4],
        };
        let value = schedule_value_from_node(&pair[1], expected)?;
        entries.push(BacnetScheduleWireTimeValue { time, value });
    }
    let daily = BacnetScheduleWireDailyProgram { entries };
    daily.validate(expected).ok()?;
    Some(daily)
}

fn schedule_period_from_node(
    node: &BacnetCreatorNode,
) -> Option<avic_engineering_core::bacnet_server_schedule::ScheduleExceptionDate> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_schedule::ScheduleExceptionDate;
    match node {
        BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 1,
            bytes,
        }) if bytes.len() == 4 => {
            let packed = u32::from_be_bytes(bytes.as_slice().try_into().ok()?);
            if (packed >> 22) as u16 != 6 {
                return None;
            }
            Some(ScheduleExceptionDate::CalendarReference {
                instance: packed & 0x003f_ffff,
            })
        }
        BacnetCreatorNode::Constructed {
            tag_number: 0,
            children,
        } if children.len() == 1 => Some(ScheduleExceptionDate::CalendarEntry {
            entry: decode_calendar_entry(&children[0])?,
        }),
        _ => Some(ScheduleExceptionDate::CalendarEntry {
            entry: decode_calendar_entry(node)?,
        }),
    }
}

fn schedule_wire_references_from_nodes(
    nodes: &[BacnetCreatorNode],
    expected_device_instance: u32,
) -> Option<Vec<avic_engineering_core::bacnet_server_schedule::ScheduleObjectPropertyReference>> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_schedule::ScheduleObjectPropertyReference;
    let mut result = Vec::new();
    let mut cursor = 0usize;
    while cursor < nodes.len() {
        let BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 0,
            bytes: object_bytes,
        }) = &nodes[cursor]
        else {
            return None;
        };
        if object_bytes.len() != 4 {
            return None;
        }
        let packed = u32::from_be_bytes(object_bytes.as_slice().try_into().ok()?);
        let object_type = (packed >> 22) as u16;
        let object_instance = packed & 0x003f_ffff;
        cursor += 1;
        let BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 1,
            bytes: property_bytes,
        }) = nodes.get(cursor)?
        else {
            return None;
        };
        if property_bytes.is_empty() || property_bytes.len() > 4 {
            return None;
        }
        let property_id = property_bytes
            .iter()
            .fold(0u32, |value, byte| (value << 8) | u32::from(*byte));
        cursor += 1;
        let mut array_index = None;
        if let Some(BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 2,
            bytes,
        })) = nodes.get(cursor)
        {
            if bytes.is_empty() || bytes.len() > 4 {
                return None;
            }
            array_index = Some(
                bytes
                    .iter()
                    .fold(0u32, |value, byte| (value << 8) | u32::from(*byte)),
            );
            cursor += 1;
        }
        if let Some(BacnetCreatorNode::Value(Value::ContextPrimitive {
            tag_number: 3,
            bytes,
        })) = nodes.get(cursor)
        {
            if bytes.len() != 4 {
                return None;
            }
            let device = u32::from_be_bytes(bytes.as_slice().try_into().ok()?);
            if (device >> 22) as u16 != 8 || (device & 0x003f_ffff) != expected_device_instance {
                return None;
            }
            cursor += 1;
        }
        let reference = ScheduleObjectPropertyReference {
            object_type,
            object_instance,
            property_id,
            array_index,
        };
        if property_id != 85 || array_index.is_some() {
            return None;
        }
        result.push(reference);
        if result.len() > 256 {
            return None;
        }
    }
    (!result.is_empty()).then_some(result)
}

// Niagara Schedule object type 17 is decoded before the Station transaction is committed.
fn decode_creator_hex_bytes(value: &str) -> Option<Vec<u8>> {
    let bytes = value.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    bytes
        .chunks_exact(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            Some(((high << 4) | low) as u8)
        })
        .collect()
}

fn decode_niagara_trend_log_creator(
    candidate: &BacnetServerDevice,
    principal: &BacnetWritePrincipal,
    request: &BacnetCreateObjectApduRequest,
    decoded: &[BacnetDecodedCreateObjectInitialValue],
    object_id: BacnetObjectId,
    server_device_instance: u32,
    store: &Arc<Mutex<TransactionalEngineeringStore>>,
) -> Result<BacnetStationObjectCreatePlan, BacnetObjectCreateFailure> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_resources::{
        BacnetHistoryExportDescriptor, BacnetHistoryRecordMode, BacnetTrendLogKind,
    };

    let invalid = |element_number| BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::TrendLogInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    let mut object_name = format!("TrendLog_{}", object_id.instance);
    let mut description = String::new();
    let mut enable = true;
    let mut stop_when_full = false;
    let mut target_reference = None;
    let mut creator_initial_properties = std::collections::BTreeMap::new();

    for (index, value) in decoded.iter().enumerate() {
        let element_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        if value.array_index.is_some() || value.priority.is_some() {
            return Err(invalid(element_number));
        }
        let raw = request
            .initial_values
            .get(index)
            .and_then(|initial| decode_creator_hex_bytes(&initial.application_data_hex))
            .filter(|bytes| !bytes.is_empty())
            .ok_or_else(|| invalid(element_number))?;
        creator_initial_properties.insert(value.property_id, raw);

        match value.property_id {
            77 | 28 => {
                let [Value::CharacterString { encoding, bytes }] = value.values.as_slice() else {
                    return Err(invalid(element_number));
                };
                let text = match *encoding {
                    0 if bytes.is_ascii() => std::str::from_utf8(bytes)
                        .map(str::to_owned)
                        .map_err(|_| invalid(element_number))?,
                    5 => String::from_utf8(bytes.clone()).map_err(|_| invalid(element_number))?,
                    _ => return Err(invalid(element_number)),
                };
                if value.property_id == 77 {
                    if text.trim().is_empty() {
                        return Err(invalid(element_number));
                    }
                    object_name = text;
                } else {
                    description = text;
                }
            }
            132 => {
                if target_reference.is_some() {
                    return Err(invalid(element_number));
                }
                target_reference = Some(
                    decode_event_enrollment_object_property_reference(
                        value,
                        server_device_instance,
                        element_number,
                    )
                    .map_err(|_| invalid(element_number))?,
                );
            }
            133 | 144 => {
                let [Value::Boolean(flag)] = value.values.as_slice() else {
                    return Err(invalid(element_number));
                };
                if value.property_id == 133 {
                    enable = *flag;
                } else {
                    stop_when_full = *flag;
                }
            }
            // Niagara accepts these initial properties on BTrendLogCreator.
            // Their exact ASN.1 payloads are retained for lossless descriptor
            // round-tripping; acquisition cadence remains Station History-owned.
            17 | 35 | 72 | 127 | 128 | 134 | 137 | 142 | 143 => {}
            _ => return Err(invalid(element_number)),
        }
    }

    let (source_object, source_property) = target_reference.ok_or_else(|| invalid(0))?;
    if source_property.property_identifier != 85 || source_property.array_index.is_some() {
        return Err(invalid(0));
    }
    let source = candidate
        .export_table
        .get(source_object)
        .map_err(|_| invalid(0))?;
    if source.point.station_id != principal.station_id
        || source.point.generation != principal.expected_station_generation
    {
        return Err(invalid(0));
    }

    let history_manager = store
        .lock()
        .map_err(|_| invalid(0))?
        .load_station_history_manager(&principal.station_id)
        .map_err(|_| invalid(0))?;
    if history_manager.generation != principal.expected_station_generation {
        return Err(invalid(0));
    }
    let history_binding = history_manager
        .resolve_point_history(&source.point.point_id)
        .map_err(|_| invalid(0))?;

    Ok(BacnetStationObjectCreatePlan::TrendLog(
        BacnetHistoryExportDescriptor {
            object_instance: object_id.instance,
            object_name,
            description,
            log_kind: BacnetTrendLogKind::TrendLog,
            record_mode: BacnetHistoryRecordMode::TimestampedValue,
            histories: vec![history_binding],
            buffer_size: 1_000,
            stop_when_full,
            enable,
            folder_id: None,
            property_revision: 1,
            creator_initial_properties,
        },
    ))
}

fn decode_niagara_schedule_creator(
    principal: &BacnetWritePrincipal,
    object_id: BacnetObjectId,
    decoded: &[BacnetDecodedCreateObjectInitialValue],
    server_device_instance: u32,
) -> Result<
    avic_engineering_core::bacnet_server_object_lifecycle::BacnetScheduleCreateSpec,
    BacnetObjectCreateFailure,
> {
    use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
    use avic_engineering_core::bacnet_server_resources::{
        BacnetScheduleBinding, BacnetScheduleDataType,
    };
    use avic_engineering_core::bacnet_server_schedule::{
        infer_niagara_schedule_value_type, BacnetScheduleWireDailyProgram,
        BacnetScheduleWireException, BacnetScheduleWireProgram, BacnetScheduleWireWeeklyProgram,
        ScheduleDateRange, ScheduleValueType, NIAGARA_SCHEDULE_CREATOR_INITIAL_PROPERTIES,
    };
    use std::collections::BTreeMap;

    let invalid = |element_number| BacnetObjectCreateFailure {
        error: BacnetObjectLifecycleError::ScheduleInvalidDescriptor,
        first_failed_element_number: element_number,
    };
    let mut properties = BTreeMap::new();
    let mut inference = Vec::with_capacity(decoded.len());
    for (index, item) in decoded.iter().enumerate() {
        let element_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        if item.array_index.is_some()
            || item.priority.is_some()
            || !NIAGARA_SCHEDULE_CREATOR_INITIAL_PROPERTIES.contains(&item.property_id)
            || properties.insert(item.property_id, item).is_some()
        {
            return Err(invalid(element_number));
        }
        inference.push((item.property_id, item.values.clone()));
    }
    let value_type = infer_niagara_schedule_value_type(&inference).ok_or_else(|| invalid(0))?;
    let property = |id: u32| properties.get(&id).copied();
    let root_nodes = |id: u32| -> Result<Vec<BacnetCreatorNode>, BacnetObjectCreateFailure> {
        let item = property(id).ok_or_else(|| invalid(0))?;
        schedule_creator_nodes(&item.values).map_err(|_| {
            let element = decoded
                .iter()
                .position(|candidate| candidate.property_id == id)
                .map(|index| u32::try_from(index + 1).unwrap_or(u32::MAX))
                .unwrap_or(0);
            invalid(element)
        })
    };
    let scalar_node = |id: u32| -> Result<BacnetCreatorNode, BacnetObjectCreateFailure> {
        let nodes = root_nodes(id)?;
        if nodes.len() != 1 {
            return Err(invalid(0));
        }
        Ok(nodes.into_iter().next().expect("one checked node"))
    };
    let decode_text = |id: u32, default: String| -> Result<String, BacnetObjectCreateFailure> {
        let Some(item) = property(id) else {
            return Ok(default);
        };
        let nodes = schedule_creator_nodes(&item.values).map_err(|_| invalid(0))?;
        let Some(BacnetCreatorNode::Value(Value::CharacterString { encoding, bytes })) =
            nodes.first()
        else {
            return Err(invalid(0));
        };
        let text = if *encoding == 0 {
            if !bytes.is_ascii() {
                return Err(invalid(0));
            }
            std::str::from_utf8(bytes)
                .map_err(|_| invalid(0))?
                .to_owned()
        } else if *encoding == 5 {
            String::from_utf8(bytes.clone()).map_err(|_| invalid(0))?
        } else {
            return Err(invalid(0));
        };
        if id == 77 && text.trim().is_empty() {
            return Err(invalid(0));
        }
        Ok(text)
    };

    let object_name = decode_text(77, format!("schedule_{}", object_id.instance))?;
    let description = decode_text(28, String::new())?;

    let effective_nodes = root_nodes(32)?;
    let (start, end) = match effective_nodes.as_slice() {
        [BacnetCreatorNode::Constructed {
            tag_number: 0,
            children,
        }] if children.len() == 2 => (
            schedule_date_from_node(&children[0]).ok_or_else(|| invalid(0))?,
            schedule_date_from_node(&children[1]).ok_or_else(|| invalid(0))?,
        ),
        [first, second] => (
            schedule_date_from_node(first).ok_or_else(|| invalid(0))?,
            schedule_date_from_node(second).ok_or_else(|| invalid(0))?,
        ),
        _ => return Err(invalid(0)),
    };
    let effective_period = ScheduleDateRange { start, end };

    let default_node = scalar_node(174)?;
    let schedule_default =
        schedule_value_from_node(&default_node, value_type).ok_or_else(|| invalid(0))?;
    let present_node = scalar_node(85)?;
    let present_value =
        schedule_value_from_node(&present_node, value_type).ok_or_else(|| invalid(0))?;

    let weekly_schedule = if property(123).is_some() {
        let nodes = root_nodes(123)?;
        if nodes.len() != 7 {
            return Err(invalid(0));
        }
        let mut days = std::array::from_fn(|_| BacnetScheduleWireDailyProgram { entries: vec![] });
        for (day_index, node) in nodes.iter().enumerate() {
            if !matches!(node, BacnetCreatorNode::Constructed { tag_number: 0, .. }) {
                return Err(invalid(0));
            }
            days[day_index] =
                schedule_daily_from_node(node, value_type).ok_or_else(|| invalid(0))?;
        }
        BacnetScheduleWireWeeklyProgram { days }
    } else {
        BacnetScheduleWireWeeklyProgram {
            days: std::array::from_fn(|_| BacnetScheduleWireDailyProgram { entries: vec![] }),
        }
    };

    let mut exception_schedule = Vec::new();
    if property(38).is_some() {
        let nodes = root_nodes(38)?;
        let mut cursor = 0usize;
        while cursor < nodes.len() {
            if let BacnetCreatorNode::Constructed {
                tag_number: u32::MAX,
                children,
            } = &nodes[cursor]
            {
                if children.len() == 3 {
                    let period =
                        schedule_period_from_node(&children[0]).ok_or_else(|| invalid(0))?;
                    if !matches!(
                        &children[1],
                        BacnetCreatorNode::Constructed { tag_number: 2, .. }
                    ) {
                        return Err(invalid(0));
                    }
                    let daily = schedule_daily_from_node(&children[1], value_type)
                        .ok_or_else(|| invalid(0))?;
                    let BacnetCreatorNode::Value(Value::ContextPrimitive {
                        tag_number: 3,
                        bytes,
                    }) = &children[2]
                    else {
                        return Err(invalid(0));
                    };
                    if bytes.is_empty() || bytes.len() > 4 {
                        return Err(invalid(0));
                    }
                    let raw = bytes
                        .iter()
                        .fold(0u32, |value, byte| (value << 8) | u32::from(*byte));
                    let priority = u8::try_from(raw)
                        .ok()
                        .filter(|value| (1..=16).contains(value))
                        .ok_or_else(|| invalid(0))?;
                    exception_schedule.push(BacnetScheduleWireException {
                        dates: vec![period],
                        daily_program: daily,
                        event_priority: priority,
                    });
                    cursor += 1;
                    continue;
                }
                return Err(invalid(0));
            }

            let period_node = nodes.get(cursor).ok_or_else(|| invalid(0))?;
            let daily_node = nodes.get(cursor + 1).ok_or_else(|| invalid(0))?;
            let priority_node = nodes.get(cursor + 2).ok_or_else(|| invalid(0))?;
            let period = schedule_period_from_node(period_node).ok_or_else(|| invalid(0))?;
            if !matches!(
                daily_node,
                BacnetCreatorNode::Constructed { tag_number: 2, .. }
            ) {
                return Err(invalid(0));
            }
            let daily =
                schedule_daily_from_node(daily_node, value_type).ok_or_else(|| invalid(0))?;
            let BacnetCreatorNode::Value(Value::ContextPrimitive {
                tag_number: 3,
                bytes,
            }) = priority_node
            else {
                return Err(invalid(0));
            };
            if bytes.is_empty() || bytes.len() > 4 {
                return Err(invalid(0));
            }
            let raw = bytes
                .iter()
                .fold(0u32, |value, byte| (value << 8) | u32::from(*byte));
            let priority = u8::try_from(raw)
                .ok()
                .filter(|value| (1..=16).contains(value))
                .ok_or_else(|| invalid(0))?;
            exception_schedule.push(BacnetScheduleWireException {
                dates: vec![period],
                daily_program: daily,
                event_priority: priority,
            });
            cursor += 3;
            if exception_schedule.len() > 256 {
                return Err(invalid(0));
            }
        }
    }

    let reference_nodes = root_nodes(54)?;
    let references = schedule_wire_references_from_nodes(&reference_nodes, server_device_instance)
        .ok_or_else(|| invalid(0))?;
    let priority_nodes = root_nodes(88)?;
    let priority_for_writing = match priority_nodes.as_slice() {
        [BacnetCreatorNode::Value(Value::Unsigned(value))] => u8::try_from(*value)
            .ok()
            .filter(|value| (1..=16).contains(value))
            .ok_or_else(|| invalid(0))?,
        _ => return Err(invalid(0)),
    };
    let out_of_service = if property(81).is_some() {
        let nodes = root_nodes(81)?;
        match nodes.as_slice() {
            [BacnetCreatorNode::Value(Value::Boolean(value))] => *value,
            _ => return Err(invalid(0)),
        }
    } else {
        false
    };

    let wire_program = BacnetScheduleWireProgram {
        value_type,
        present_value,
        out_of_service,
        effective_period,
        weekly_schedule,
        exception_schedule,
        schedule_default,
        list_of_object_property_references: references,
        priority_for_writing,
        calendar_reference: None,
    };
    wire_program.validate().map_err(|_| invalid(0))?;
    let data_type = match value_type {
        ScheduleValueType::Boolean => BacnetScheduleDataType::Boolean,
        ScheduleValueType::Unsigned => BacnetScheduleDataType::Unsigned,
        ScheduleValueType::Signed => BacnetScheduleDataType::Signed,
        ScheduleValueType::Real => BacnetScheduleDataType::Real,
        ScheduleValueType::Enumerated => BacnetScheduleDataType::Enumerated,
        ScheduleValueType::String => BacnetScheduleDataType::String,
    };
    Ok(
        avic_engineering_core::bacnet_server_object_lifecycle::BacnetScheduleCreateSpec {
            object_name,
            description,
            data_type,
            binding: BacnetScheduleBinding {
                station_id: principal.station_id.clone(),
                schedule_id: format!("bacnet-schedule-{}", object_id.instance),
                generation: principal.expected_station_generation,
            },
            folder_id: None,
            program: None,
            wire_program: Some(wire_program),
        },
    )
}

fn decode_create_initial_values(
    request: &BacnetCreateObjectApduRequest,
) -> Result<Vec<BacnetDecodedCreateObjectInitialValue>, BacnetObjectCreateFailure> {
    request.decode_initial_values().map_err(|failure| {
        let error = match request.object_type {
            6 => BacnetObjectLifecycleError::CalendarInvalidDescriptor,
            9 => BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
            15 => BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
            17 => BacnetObjectLifecycleError::ScheduleInvalidDescriptor,
            20 => BacnetObjectLifecycleError::TrendLogInvalidDescriptor,
            _ => BacnetObjectLifecycleError::UnsupportedCreator,
        };
        BacnetObjectCreateFailure {
            error,
            first_failed_element_number: failure.element_number,
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteObjectApduRequest {
    object: BacnetObjectId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceCommunicationControlApduRequest {
    mode: BacnetDeviceCommunicationMode,
    duration_minutes: Option<u16>,
    #[serde(default)]
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReinitializeDeviceApduRequest {
    operation: BacnetReinitializeOperation,
    #[serde(default)]
    password: Option<String>,
}

/// Station adapter: re-authorizes, atomically persists file bytes + descriptor
/// + audit, and returns only after durable commit.
type AtomicFileWriteCommitter = Box<
    dyn FnMut(
            &BacnetServerDevice,
            &BacnetWritePrincipal,
            &BacnetServerRpcRequest,
            &TrustedWorkerIngressBinding,
            BacnetFileContentSnapshot,
            BacnetFileWritePlan,
        ) -> Result<BacnetFileWriteCommit, String>
        + Send,
>;
type FileDescriptorWriteCommitter = Box<
    dyn FnMut(
            &BacnetWritePrincipal,
            u64,
            BacnetFileDescriptorWriteCommit,
            BacnetFileWriteAuditEvent,
        ) -> Result<BacnetFileDescriptorWriteCommit, String>
        + Send,
>;

/// Wire-level AtomicWriteFile payload. The content revision is deliberately
/// absent: it is a Station-side compare-and-swap token, never supplied by a
/// BACnet client or trusted from the C Worker.
#[derive(Deserialize)]
#[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
enum AtomicWriteFileApduRequest {
    Stream {
        object: BacnetObjectId,
        start_position: i32,
        file_data: Vec<u8>,
    },
    Record {
        object: BacnetObjectId,
        start_record: i32,
        file_record_data: Vec<Vec<u8>>,
    },
}

/// Wire-level SubscribeCOV and SubscribeCOVProperty payload. The subscriber
/// address/port are always supplied by the datalink envelope, never this JSON.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CovSubscribeApduRequest {
    subscriber_process_id: u32,
    monitored_object: BacnetObjectId,
    confirmed_notifications: bool,
    lifetime_seconds: u32,
    #[serde(default)]
    cancellation: bool,
    #[serde(default)]
    property_id: Option<u32>,
    #[serde(default)]
    array_index: Option<u32>,
    #[serde(default)]
    cov_increment: Option<f64>,
}

fn cov_monotonic_now_ms() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

/// Server-side callbacks. Implementations must consult the live security
/// authority and durable Station store; none of these callbacks are fed by
/// principal or role data from the BACnet APDU.
struct CommandAuthorityPreflightGateReset(Arc<AtomicBool>);

impl Drop for CommandAuthorityPreflightGateReset {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct BacnetServerRuntimeDispatcher {
    device: BacnetServerDevice,
    resolve_principal: PrincipalResolver,
    authorize_peer: PeerAuthorizer,
    authorize_peer_with_binding: Option<BindingPeerAuthorizer>,
    authorize_write: WriteAuthorizer,
    durable_commit: DurableModelAuditCommit,
    point_write_dispatcher: Option<PointWriteDispatcher>,
    file_snapshot: Option<FileSnapshotResolver>,
    authorize_file_write: Option<FileWriteAuthorizer>,
    file_write_commit: Option<AtomicFileWriteCommitter>,
    file_descriptor_write_commit: Option<FileDescriptorWriteCommitter>,
    file_modification_clock: Option<FileModificationClock>,
    device_handler: Option<DeviceHandlerRuntime>,
    object_lifecycle_policy: BacnetObjectLifecyclePolicy,
    authorize_object_lifecycle: Option<ObjectLifecycleAuthorizer>,
    object_lifecycle_commit: Option<ObjectLifecycleCommitter>,
    contextual_object_lifecycle_commit: Option<ContextualObjectLifecycleCommitter>,
    authorize_object_create: Option<ObjectCreateAuthorizer>,
    object_create_manager: Option<ObjectCreateManager>,
    host_control_client_slot: Option<HostControlClientSlot>,
    durable_point_write_commit: Option<ContextualDurableWriteCommit>,
    durable_point_write_replay_lookup: Option<ContextualDurableWriteReplayLookup>,
    pending_point_writes: BTreeMap<String, PendingPointWriteCommit>,
    /// Durable Station Point publication cursor consumed by the Server projection.
    last_point_publication_event_id: u64,
    /// Recovered history is a baseline, not a burst of new COV changes.
    point_publication_cursor_initialized: bool,
    /// Monotonic time supplied by the Station owner for the active RPC.
    current_monotonic_ms: Option<u64>,
    /// Set only around a dispatcher call whose Station command-authority
    /// preflight has succeeded. Direct dispatch remains fail-closed.
    command_authority_preflight_gate: Option<Arc<AtomicBool>>,
}

fn resolve_wpm_committed_prefix<F>(
    command_id: &str,
    successful_count: usize,
    mut replay_exists: F,
) -> Option<usize>
where
    F: FnMut(&str, usize) -> Option<bool>,
{
    let mut committed_prefix = 0usize;
    for prefix_count in 1..successful_count {
        let prefix_id = format!("{}-partial-{prefix_count}", command_id);
        if replay_exists(&prefix_id, committed_prefix)? {
            committed_prefix = prefix_count;
        }
    }
    Some(committed_prefix)
}

impl BacnetServerRuntimeDispatcher {
    /// Read-only convenience constructor backed by the durable Station
    /// peer registry store. The caller must keep the store alive for the
    /// lifetime of the Station owner so its exclusive process lock is held.
    pub fn new_read_only_with_station_peer_registry_store<Clock>(
        device: BacnetServerDevice,
        store: &BacnetPeerRegistryStore,
        now_ms: Clock,
    ) -> Self
    where
        Clock: Fn() -> u64 + Send + Sync + 'static,
    {
        Self::new_read_only_with_station_peer_registry(device, store.shared_registry(), now_ms)
    }

    /// Construct a read-only dispatcher while retaining the durable Store
    /// (and its exclusive process lock) for the full dispatcher lifetime.
    pub fn new_read_only_with_owned_station_peer_registry_store<Clock>(
        device: BacnetServerDevice,
        store: Arc<BacnetPeerRegistryStore>,
        now_ms: Clock,
    ) -> Self
    where
        Clock: Fn() -> u64 + Send + Sync + 'static,
    {
        let registry = store.shared_registry();
        let registry_for_resolve = Arc::clone(&registry);
        let store_guard = Arc::clone(&store);
        let clock = Arc::new(now_ms);
        let clock_for_resolve = Arc::clone(&clock);
        let clock_for_peer_authorization = Arc::clone(&clock);
        let mut dispatcher = Self::new(
            device,
            |_request, _binding| Err("bacnet_peer_resolver_not_initialized".to_owned()),
            |_principal, _request| Ok(()),
            |_request| Err("bacnet_server_write_authority_not_configured".to_owned()),
            |_device, _events| Err("bacnet_server_durable_commit_not_configured".to_owned()),
        )
        .with_station_peer_registry(registry, move || clock_for_peer_authorization());
        // Keep the durable Store (and its exclusive process lock) alive inside
        // a callback that is not replaced by with_station_peer_registry().
        dispatcher.resolve_principal = Box::new(move |request, binding| {
            let _store_lock_lifetime = &store_guard;
            let now = clock_for_resolve();
            let guard = registry_for_resolve
                .read()
                .map_err(|_| "bacnet_peer_registry_lock_poisoned".to_owned())?;
            guard
                .resolve_from_binding(request, binding, now)
                .map_err(|error| format!("bacnet_peer_resolve:{error:?}"))
        });
        dispatcher
    }

    /// Construct a BACnet Server dispatcher that permits only registry-scoped
    /// reads. Every write and lifecycle mutation remains explicitly denied
    /// until a Station-owned command authority and durable model/audit commit
    /// are supplied by the production composition.
    pub fn new_read_only_with_station_peer_registry<Clock>(
        device: BacnetServerDevice,
        registry: Arc<std::sync::RwLock<BacnetPeerRegistry>>,
        now_ms: Clock,
    ) -> Self
    where
        Clock: Fn() -> u64 + Send + Sync + 'static,
    {
        let resolve_registry = Arc::clone(&registry);
        let resolve_clock = Arc::new(now_ms);
        let clock_for_resolve = Arc::clone(&resolve_clock);
        let dispatcher = Self::new(
            device,
            move |request, binding| {
                let now = clock_for_resolve();
                let guard = resolve_registry
                    .read()
                    .map_err(|_| "bacnet_peer_registry_lock_poisoned".to_owned())?;
                guard
                    .resolve_from_binding(request, binding, now)
                    .map_err(|error| format!("bacnet_peer_resolve:{error:?}"))
            },
            |_principal, _request| Ok(()),
            |_request| Err("bacnet_server_write_authority_not_configured".to_owned()),
            |_device, _events| Err("bacnet_server_durable_commit_not_configured".to_owned()),
        );
        dispatcher.with_station_peer_registry(registry, move || resolve_clock())
    }

    /// durable_commit must atomically persist the candidate Server model and
    /// the complete audit batch before this dispatcher returns a Write ACK.
    pub fn new<Resolve, PeerAuthorize, WriteAuthorize, Commit>(
        device: BacnetServerDevice,
        resolve_principal: Resolve,
        authorize_peer: PeerAuthorize,
        authorize_write: WriteAuthorize,
        durable_commit: Commit,
    ) -> Self
    where
        Resolve: FnMut(
                &BacnetServerRpcRequest,
                &TrustedWorkerIngressBinding,
            ) -> Result<BacnetWritePrincipal, String>
            + Send
            + 'static,
        PeerAuthorize: FnMut(&BacnetWritePrincipal, &BacnetServerRpcRequest) -> Result<(), String>
            + Send
            + 'static,
        WriteAuthorize:
            FnMut(&BacnetWriteAuthorizationRequest) -> Result<(), String> + Send + 'static,
        Commit: FnMut(&BacnetServerDevice, &[BacnetWriteAuditEvent]) -> Result<(), String>
            + Send
            + 'static,
    {
        Self {
            device,
            resolve_principal: Box::new(resolve_principal),
            authorize_peer: Box::new(authorize_peer),
            authorize_peer_with_binding: None,
            authorize_write: Box::new(authorize_write),
            durable_commit: Box::new(durable_commit),
            point_write_dispatcher: None,
            file_snapshot: None,
            authorize_file_write: None,
            file_write_commit: None,
            file_descriptor_write_commit: None,
            file_modification_clock: None,
            device_handler: None,
            object_lifecycle_policy: BacnetObjectLifecyclePolicy::default(),
            authorize_object_lifecycle: None,
            object_lifecycle_commit: None,
            contextual_object_lifecycle_commit: None,
            authorize_object_create: None,
            object_create_manager: None,
            host_control_client_slot: None,
            durable_point_write_commit: None,
            durable_point_write_replay_lookup: None,
            pending_point_writes: BTreeMap::new(),
            last_point_publication_event_id: 0,
            point_publication_cursor_initialized: false,
            current_monotonic_ms: None,
            command_authority_preflight_gate: None,
        }
    }

    /// Bind the Station owner to the sole Host Supervisor queue after both
    /// owners have started. An empty slot is fail-closed for physical writes.
    pub fn with_host_control_client_slot(mut self, slot: HostControlClientSlot) -> Self {
        self.host_control_client_slot = Some(slot);
        self
    }

    /// Install the durable Server projection + write-audit transaction. It
    /// preserves Station generation; Create/Delete use the lifecycle commit.
    pub fn with_transactional_server_write_store(
        mut self,
        store: Arc<TransactionalEngineeringStore>,
    ) -> Self {
        let replay_store = Arc::clone(&store);
        self.durable_point_write_commit = Some(Box::new(
            move |command_id, request, principal, candidate, events| {
                store
                    .commit_bacnet_server_write(
                        command_id,
                        request.station_generation,
                        &principal.station_id,
                        &principal.principal_id,
                        principal.lease_epoch,
                        &request.peer_id(),
                        candidate,
                        events,
                    )
                    .map_err(|error| format!("bacnet_server_write_commit:{error:?}"))?;
                store
                    .load_bacnet_server_projection(&principal.station_id)
                    .map_err(|error| format!("bacnet_server_projection_refresh:{error:?}"))?
                    .ok_or_else(|| "bacnet_server_projection_missing_after_write_commit".to_owned())
            },
        ));
        self.durable_point_write_replay_lookup =
            Some(Box::new(move |command_id, request, principal, event| {
                replay_store
                    .lookup_bacnet_server_write_replay(
                        command_id,
                        &principal.station_id,
                        request.station_generation,
                        &principal.principal_id,
                        &request.peer_id(),
                        &event.point_id,
                        event.object,
                        event.property_id,
                        event.priority.0,
                        &event.requested_value,
                    )
                    .map_err(|error| format!("bacnet_server_write_replay:{error:?}"))
            }));
        self
    }

    /// Replace the default-deny point-write authorizer with an explicit
    /// Station-side gate. Production must pair this with the peer registry,
    /// Host Control client slot, transactional write store and the Host's
    /// LEASE → ARB → VALID admission path; this callback is not a Worker grant.
    pub fn with_write_authorizer<Authorize>(mut self, authorize: Authorize) -> Self
    where
        Authorize: FnMut(&BacnetWriteAuthorizationRequest) -> Result<(), String> + Send + 'static,
    {
        self.authorize_write = Box::new(authorize);
        self
    }

    /// Permit the ordinary Server WriteProperty validator only while the
    /// Station owner is executing a command-authority-preflighted dispatch.
    /// Calling dispatch() directly never opens this gate.
    pub fn with_command_authority_preflight_write_gate(mut self) -> Self {
        let gate = Arc::new(AtomicBool::new(false));
        let authorize_gate = Arc::clone(&gate);
        self.authorize_write = Box::new(move |_authorization| {
            if authorize_gate.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err("bacnet_server_command_authority_preflight_required".to_owned())
            }
        });
        self.command_authority_preflight_gate = Some(gate);
        self
    }

    /// Add a binding-aware peer authorization stage. This is intended for
    /// Station peer registries: it must re-check the live Worker lease and
    /// exact Station generation/epoch for every APDU. The legacy authorizer
    /// remains in place and both stages must succeed.
    pub fn with_binding_peer_authorizer<Authorize>(mut self, authorize: Authorize) -> Self
    where
        Authorize: FnMut(
                &BacnetWritePrincipal,
                &BacnetServerRpcRequest,
                &TrustedWorkerIngressBinding,
                &[BacnetObjectId],
            ) -> Result<(), String>
            + Send
            + 'static,
    {
        self.authorize_peer_with_binding = Some(Box::new(authorize));
        self
    }

    /// Attach the dispatcher's live authorization view directly to the
    /// durable Station peer-registry store. The store retains the exclusive
    /// process lock; every later replacement/revocation is published to the
    /// dispatcher only after the snapshot commit succeeds.
    pub fn with_station_peer_registry_store<Clock>(
        self,
        store: &BacnetPeerRegistryStore,
        now_ms: Clock,
    ) -> Self
    where
        Clock: Fn() -> u64 + Send + Sync + 'static,
    {
        self.with_station_peer_registry(store.shared_registry(), now_ms)
    }

    /// Bind peer resolution and per-APDU object authorization to one
    /// Station-owned immutable registry snapshot. The registry must be
    /// replaced only after its durable Station configuration transaction
    /// commits. The supplied clock must be the same monotonic clock domain
    /// used when grants are issued and the ingress lease is validated.
    pub fn with_station_peer_registry<Clock>(
        mut self,
        registry: Arc<std::sync::RwLock<BacnetPeerRegistry>>,
        now_ms: Clock,
    ) -> Self
    where
        Clock: Fn() -> u64 + Send + Sync + 'static,
    {
        let clock = Arc::new(now_ms);
        let resolve_registry = Arc::clone(&registry);
        let resolve_clock = Arc::clone(&clock);
        self.resolve_principal = Box::new(move |request, binding| {
            let now = resolve_clock();
            let guard = resolve_registry
                .read()
                .map_err(|_| "bacnet_peer_registry_lock_poisoned".to_owned())?;
            guard
                .resolve_from_binding(request, binding, now)
                .map_err(|error| format!("bacnet_peer_resolve:{error:?}"))
        });

        self.authorize_peer_with_binding =
            Some(Box::new(move |principal, request, binding, objects| {
                let now = clock();
                let guard = registry
                    .read()
                    .map_err(|_| "bacnet_peer_registry_lock_poisoned".to_owned())?;
                guard
                    .authorize_objects_from_binding(principal, request, binding, objects, now)
                    .map_err(|error| format!("bacnet_peer_authorize:{error:?}"))
            }));
        self
    }

    /// Re-check the canonical Engineering Store generation for every
    /// incoming APDU. A redeployment or concurrent engineering commit makes
    /// this dispatcher fail closed rather than serving a stale projection.
    pub fn with_station_generation_guard(
        mut self,
        store: TransactionalEngineeringStore,
        expected_generation: u64,
    ) -> Self {
        let Some(mut peer_authorizer) = self.authorize_peer_with_binding.take() else {
            self.authorize_peer_with_binding =
                Some(Box::new(|_principal, _request, _binding, _objects| {
                    Err("bacnet_station_generation_guard_requires_peer_authorizer".to_owned())
                }));
            return self;
        };
        self.authorize_peer_with_binding =
            Some(Box::new(move |principal, request, binding, objects| {
                let current_generation = store
                    .load_current_station_generation()
                    .map_err(|error| format!("bacnet_engineering_generation_read:{error:?}"))?;
                if current_generation != Some(expected_generation) {
                    return Err("bacnet_engineering_station_generation_changed".to_owned());
                }
                peer_authorizer(principal, request, binding, objects)
            }));
        self
    }

    fn publish_initial_cov_for_export(
        &mut self,
        runtime: &mut StationRuntime,
        object: BacnetObjectId,
        now_monotonic_ms: u64,
    ) -> Result<(), &'static str> {
        let exported = self
            .device
            .export_table
            .get(object)
            .map_err(|_| "bacnet_cov_export_missing")?
            .clone();
        if exported.point.station_id != runtime.station_id()
            || exported.point.generation != runtime.generation()
        {
            return Err("bacnet_cov_export_point_binding_stale");
        }
        let Some(point) = runtime.point_snapshot(&exported.point.point_id) else {
            return Ok(());
        };
        if point.generation != runtime.generation()
            || point.quality != crate::station_runtime::PointQuality::Good
            || runtime
                .point_receive_monotonic_ns(&exported.point.point_id)
                .is_none()
        {
            return Ok(());
        }
        let value = station_point_export_value(&point, exported.object_type)
            .ok_or("bacnet_cov_export_point_value_type_mismatch")?;
        if point.sequence == 0 {
            return Err("bacnet_cov_export_point_sequence_invalid");
        }
        let next_value_revision = if value != exported.present_value {
            Some(
                exported
                    .value_revision
                    .checked_add(1)
                    .ok_or("bacnet_cov_export_value_revision_exhausted")?,
            )
        } else {
            None
        };
        let source = BacnetCovSourceSnapshot {
            object,
            property: BacnetCovPropertyReference::PRESENT_VALUE,
            value: value.clone(),
            source_revision: point.sequence,
            station_generation: point.generation,
        };
        runtime
            .publish_bacnet_cov_source(&source, now_monotonic_ms)
            .map_err(|_| "bacnet_cov_initial_source_publish_failed")?;
        if let Some(next_value_revision) = next_value_revision {
            let current = self
                .device
                .export_table
                .get_mut(object)
                .map_err(|_| "bacnet_cov_export_disappeared")?;
            if current.value_revision != exported.value_revision
                || current.present_value != exported.present_value
            {
                return Err("bacnet_cov_export_changed_during_initial_publish");
            }
            current.present_value = value;
            current.value_revision = next_value_revision;
        }
        Ok(())
    }

    fn publish_station_point_publications(
        &mut self,
        runtime: &mut StationRuntime,
        now_monotonic_ms: u64,
    ) {
        const PAGE_SIZE: usize = 256;
        if runtime.state() != crate::station_runtime::StationRuntimeState::Running {
            return;
        }
        if !self.point_publication_cursor_initialized {
            // Reconcile one current, fresh value per exported Point before
            // consuming live events. This repairs a dispatcher restart without
            // replaying the entire historical WAL as a burst of COV changes.
            let exported_objects: Vec<_> = self
                .device
                .export_table
                .objects
                .values()
                .map(|exported| exported.id)
                .collect();
            for object in exported_objects {
                if let Err(error) =
                    self.publish_initial_cov_for_export(runtime, object, now_monotonic_ms)
                {
                    eprintln!("BACnet Server Point projection reconciliation failed: {error}");
                    runtime.fault_owner();
                    return;
                }
            }
            self.last_point_publication_event_id = runtime.point_publication_sequence();
            self.point_publication_cursor_initialized = true;
            return;
        }
        if runtime.point_publication_sequence() <= self.last_point_publication_event_id {
            return;
        }

        let mut cursor = self.last_point_publication_event_id;
        loop {
            let events = match runtime.point_publications_since(cursor, PAGE_SIZE) {
                Some(events) => events,
                None => {
                    eprintln!(
                        "BACnet Server Point projection lost its Station publication cursor: {cursor}"
                    );
                    runtime.fault_owner();
                    return;
                }
            };
            if events.is_empty() {
                break;
            }
            let page_len = events.len();
            for event in events {
                if event.event_id <= cursor {
                    continue;
                }
                if event.point.generation == runtime.generation()
                    && event.point.quality == crate::station_runtime::PointQuality::Good
                {
                    let mapped_exports: Vec<_> = self
                        .device
                        .export_table
                        .objects
                        .values()
                        .filter(|exported| {
                            exported.point.station_id == runtime.station_id()
                                && exported.point.point_id == event.point_id
                                && exported.point.generation == event.point.generation
                        })
                        .cloned()
                        .collect();

                    for exported in mapped_exports {
                        let Some(value) =
                            station_point_export_value(&event.point, exported.object_type)
                        else {
                            eprintln!(
                                "BACnet Server export value type mismatch for Station Point {}",
                                event.point_id
                            );
                            runtime.fault_owner();
                            return;
                        };
                        let next_value_revision = if value != exported.present_value {
                            match exported.value_revision.checked_add(1) {
                                Some(revision) => Some(revision),
                                None => {
                                    eprintln!("BACnet Server export value revision exhausted");
                                    runtime.fault_owner();
                                    return;
                                }
                            }
                        } else {
                            None
                        };
                        if event.point.sequence == 0 {
                            eprintln!("BACnet Server Point publication has a zero source revision");
                            runtime.fault_owner();
                            return;
                        }
                        let source = BacnetCovSourceSnapshot {
                            object: exported.id,
                            property: BacnetCovPropertyReference::PRESENT_VALUE,
                            value: value.clone(),
                            source_revision: event.point.sequence,
                            station_generation: event.point.generation,
                        };
                        if let Err(error) =
                            runtime.publish_bacnet_cov_source(&source, now_monotonic_ms)
                        {
                            eprintln!("BACnet Server COV source publication failed: {error:?}");
                            runtime.fault_owner();
                            return;
                        }
                        if let Some(next_value_revision) = next_value_revision {
                            match self.device.export_table.get_mut(exported.id) {
                                Ok(current)
                                    if current.value_revision == exported.value_revision
                                        && current.present_value == exported.present_value =>
                                {
                                    current.present_value = value;
                                    current.value_revision = next_value_revision;
                                }
                                _ => {
                                    eprintln!(
                                        "BACnet Server export changed while Station Point publication was being committed"
                                    );
                                    runtime.fault_owner();
                                    return;
                                }
                            }
                        }
                    }
                }
                cursor = event.event_id;
                self.last_point_publication_event_id = cursor;
            }
            if page_len < PAGE_SIZE {
                break;
            }
        }
    }

    pub fn device(&self) -> &BacnetServerDevice {
        &self.device
    }

    /// Enable Niagara-style dynamic object lifecycle only when both the
    /// Station policy and live authority callback explicitly permit it.
    /// The commit callback must atomically persist the candidate Server model
    /// and lifecycle audit before a BACnet success response is returned.
    pub fn with_object_lifecycle_services<Authorize, Commit>(
        mut self,
        policy: BacnetObjectLifecyclePolicy,
        authorize: Authorize,
        commit: Commit,
    ) -> Self
    where
        Authorize: FnMut(
                &BacnetWritePrincipal,
                BacnetObjectId,
                BacnetObjectLifecycleOperation,
            ) -> Result<(), String>
            + Send
            + 'static,
        Commit: FnMut(&BacnetServerDevice, &BacnetObjectLifecycleAuditEvent) -> Result<(), String>
            + Send
            + 'static,
    {
        self.object_lifecycle_policy = policy;
        self.authorize_object_lifecycle = Some(Box::new(authorize));
        self.object_lifecycle_commit = Some(Box::new(commit));
        self
    }

    /// Prefer a commit callback that receives the trusted Station principal.
    /// Implementations must compare expected_station_generation and lease_epoch
    /// inside the same durable transaction that persists the candidate and audit.
    /// This is the safe integration point for the canonical Station store.
    pub fn with_contextual_object_lifecycle_commit<Commit>(mut self, commit: Commit) -> Self
    where
        Commit: FnMut(
                &BacnetWritePrincipal,
                &BacnetServerDevice,
                &BacnetObjectLifecycleAuditEvent,
            ) -> Result<(), String>
            + Send
            + 'static,
    {
        self.contextual_object_lifecycle_commit = Some(Box::new(commit));
        self
    }

    /// Install the Station-owned CreateObject manager bridge. The manager
    /// receives lossless APDU initial-value bytes and must resolve them through
    /// the typed Niagara Creator and canonical Station managers. It must not
    /// trust peer-supplied component identities or bindings. The durable commit
    /// persists candidate model + audit before the ACK can be returned.
    fn with_object_create_services<Authorize, Create, Commit>(
        mut self,
        policy: BacnetObjectLifecyclePolicy,
        authorize: Authorize,
        create: Create,
        commit: Commit,
    ) -> Self
    where
        Authorize:
            FnMut(&BacnetWritePrincipal, u16, Option<u32>) -> Result<(), String> + Send + 'static,
        Create: FnMut(
                &mut BacnetServerDevice,
                &BacnetWritePrincipal,
                &BacnetCreateObjectApduRequest,
                BacnetObjectLifecyclePolicy,
            ) -> Result<BacnetObjectId, BacnetObjectCreateFailure>
            + Send
            + 'static,
        Commit: FnMut(&BacnetServerDevice, &BacnetObjectLifecycleAuditEvent) -> Result<(), String>
            + Send
            + 'static,
    {
        self.object_lifecycle_policy = policy;
        self.authorize_object_create = Some(Box::new(authorize));
        self.object_create_manager = Some(Box::new(create));
        self.object_lifecycle_commit = Some(Box::new(commit));
        self
    }

    /// Install a typed Station-manager resolver and route its result through
    /// the registered Niagara Creator. The resolver must decode APDU properties
    /// and obtain component bindings/references from trusted Station managers.
    /// The dispatcher supplies decoded values and the already-resolved Object ID;
    /// the resolver must return a staged plan without mutating persistent state.
    ///
    /// Property decode failures should report the one-based initial-value index.
    /// Creator/model failures are request-level and therefore report index zero.
    fn with_typed_station_object_create_services<Authorize, ResolvePlan, Commit>(
        self,
        policy: BacnetObjectLifecyclePolicy,
        authorize: Authorize,
        mut resolve_plan: ResolvePlan,
        commit: Commit,
    ) -> Self
    where
        Authorize:
            FnMut(&BacnetWritePrincipal, u16, Option<u32>) -> Result<(), String> + Send + 'static,
        ResolvePlan: FnMut(
                &BacnetServerDevice,
                &BacnetWritePrincipal,
                &BacnetCreateObjectApduRequest,
                &[BacnetDecodedCreateObjectInitialValue],
                BacnetObjectId,
            ) -> Result<BacnetStationObjectCreatePlan, BacnetObjectCreateFailure>
            + Send
            + 'static,
        Commit: FnMut(&BacnetServerDevice, &BacnetObjectLifecycleAuditEvent) -> Result<(), String>
            + Send
            + 'static,
    {
        self.with_object_create_services(
            policy,
            authorize,
            move |candidate, principal, request, creator_policy| {
                // Preserve BObjectHandler order from Niagara:
                // known type/createEnabled -> next Object ID -> Creator lookup
                // -> duplicate/range checks -> create/export -> Initial Values.
                validate_create_object_type(creator_policy, request.object_type).map_err(
                    |error| BacnetObjectCreateFailure {
                        error,
                        first_failed_element_number: 0,
                    },
                )?;
                let object_id = allocate_create_object_id(
                    candidate,
                    request.object_type,
                    request.requested_instance,
                )
                .map_err(|error| BacnetObjectCreateFailure {
                    error,
                    first_failed_element_number: 0,
                })?;
                resolve_creator_kind(request.object_type).map_err(|error| {
                    BacnetObjectCreateFailure {
                        error,
                        first_failed_element_number: 0,
                    }
                })?;
                ensure_create_object_id_available(candidate, object_id).map_err(|error| {
                    BacnetObjectCreateFailure {
                        error,
                        first_failed_element_number: 0,
                    }
                })?;
                validate_create_object_id_range(object_id).map_err(|error| {
                    BacnetObjectCreateFailure {
                        error,
                        first_failed_element_number: 0,
                    }
                })?;
                // Niagara calls checkProperties() and
                // isInitialValueSupported() for the ordered list before it
                // decodes/writes any property value. Keep this gate ahead of
                // the Station resolver so rejected properties cannot trigger
                // manager work or be misreported as malformed application data.
                let property_ids: Vec<u32> = request
                    .initial_values
                    .iter()
                    .map(|value| value.property_id)
                    .collect();
                validate_creator_initial_values(request.object_type, &property_ids).map_err(
                    |(error, first_failed_element_number)| BacnetObjectCreateFailure {
                        error,
                        first_failed_element_number,
                    },
                )?;
                let decoded = decode_create_initial_values(request)?;
                let plan = resolve_plan(candidate, principal, request, &decoded, object_id)?;
                if plan.object_type() != request.object_type {
                    return Err(BacnetObjectCreateFailure {
                        error: BacnetObjectLifecycleError::UnsupportedCreator,
                        first_failed_element_number: 0,
                    });
                }
                let created_id = plan
                    .apply(candidate, creator_policy, Some(object_id.instance))
                    .map_err(|error| BacnetObjectCreateFailure {
                        error,
                        first_failed_element_number: 0,
                    })?;
                Ok(created_id)
            },
            commit,
        )
    }

    /// Install a typed Niagara Creator bridge whose commit cannot lose the
    /// trusted ingress principal. The contextual committer is the only commit
    /// path used by this builder; the legacy callback installed internally is
    /// deliberately unreachable because dispatch prefers the contextual one.
    ///
    /// The committer must atomically compare the Station generation and live
    /// lease epoch, persist the canonical Station component/projection and
    /// append the lifecycle audit before the dispatcher may return an ACK.
    fn with_contextual_typed_station_object_create_services<Authorize, ResolvePlan, Commit>(
        self,
        policy: BacnetObjectLifecyclePolicy,
        authorize: Authorize,
        resolve_plan: ResolvePlan,
        commit: Commit,
    ) -> Self
    where
        Authorize:
            FnMut(&BacnetWritePrincipal, u16, Option<u32>) -> Result<(), String> + Send + 'static,
        ResolvePlan: FnMut(
                &BacnetServerDevice,
                &BacnetWritePrincipal,
                &BacnetCreateObjectApduRequest,
                &[BacnetDecodedCreateObjectInitialValue],
                BacnetObjectId,
            ) -> Result<BacnetStationObjectCreatePlan, BacnetObjectCreateFailure>
            + Send
            + 'static,
        Commit: FnMut(
                &BacnetWritePrincipal,
                &BacnetServerDevice,
                &BacnetObjectLifecycleAuditEvent,
            ) -> Result<(), String>
            + Send
            + 'static,
    {
        self.with_typed_station_object_create_services(
            policy,
            authorize,
            resolve_plan,
            |_device, _event| Ok(()),
        )
        .with_contextual_object_lifecycle_commit(commit)
    }

    /// Compose the Niagara Calendar and NotificationClass Creators with the
    /// canonical Station manifest store. No plan-resolver callback is accepted.
    /// Component identity is derived from the allocated Object Identifier and
    /// trusted ingress Station generation.
    ///
    /// This adapter materializes Calendar, EventEnrollment and
    /// NotificationClass Creator requests. EventEnrollment is accepted only
    /// for Event_Parameter CHOICEs whose complete payload is represented by
    /// the Station descriptor (ChangeOfState typed PropertyStates, both
    /// Niagara COV criteria, FloatingLimit setpoint references, and the
    /// supported OutOfRange family).
    /// Ambiguous context-BOOLEAN PropertyStates, unsupported CHOICEs, lossy
    /// recipient forms and malformed references remain fail-closed.
    ///
    /// Schedule Creator inputs are decoded into the typed, lossless wire
    /// program. TrendLog Creator inputs resolve the local DeviceObjectProperty
    /// reference to a Station point and then to exactly one enabled Station
    /// History binding. The same lifecycle manifest transaction advances the
    /// History dependency graph, so no TrendLog can outlive its source History.
    /// No incomplete descriptor is exported and no false ComplexACK is returned.
    pub fn with_transactional_station_store(
        self,
        policy: BacnetObjectLifecyclePolicy,
        authorize_create: impl FnMut(&BacnetWritePrincipal, u16, Option<u32>) -> Result<(), String>
            + Send
            + 'static,
        authorize_lifecycle: impl FnMut(
                &BacnetWritePrincipal,
                BacnetObjectId,
                BacnetObjectLifecycleOperation,
            ) -> Result<(), String>
            + Send
            + 'static,
        store: Arc<Mutex<TransactionalEngineeringStore>>,
        registry: Arc<BlockTypeRegistry>,
    ) -> Self {
        let server_device_instance = self.device.device_instance;
        self.with_object_lifecycle_services(
            policy,
            authorize_lifecycle,
            |_device, _event| Ok(()),
        )
        .with_contextual_typed_station_object_create_services(
            policy,
            authorize_create,
            // The dispatcher retains this resolver for its lifetime; move the shared store Arc into it.
            move |candidate, principal, request, decoded, object_id| {
                if !matches!(request.object_type, 6 | 9 | 15 | 17 | 20) {
                    return Err(BacnetObjectCreateFailure {
                        error: BacnetObjectLifecycleError::UnsupportedCreator,
                        first_failed_element_number: 0,
                    });
                }
                // Validate the complete nested application/context-tag tree
                // before interpreting any Creator property. This prevents a
                // truncated or mismatched BACnet constructed value from being
                // accepted as a scalar by the legacy property adapter.
                for (index, initial) in decoded.iter().enumerate() {
                    avic_engineering_core::bacnet_creator_decode::decode_creator_values(
                        &initial.values,
                    ).map_err(|_| BacnetObjectCreateFailure {
                        error: match request.object_type {
                            6 => BacnetObjectLifecycleError::CalendarInvalidDescriptor,
                            9 => BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                            15 => BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
                            17 => BacnetObjectLifecycleError::ScheduleInvalidDescriptor,
                            20 => BacnetObjectLifecycleError::TrendLogInvalidDescriptor,
                            _ => BacnetObjectLifecycleError::UnsupportedCreator,
                        },
                        first_failed_element_number: u32::try_from(index + 1).unwrap_or(u32::MAX),
                    })?;
                }
                if request.object_type == 20 {
                    return decode_niagara_trend_log_creator(
                        candidate,
                        principal,
                        request,
                        decoded,
                        object_id,
                        server_device_instance,
                        &store,
                    );
                }
                let default_name = match request.object_type {
                    6 => format!("calendar_{}", object_id.instance),
                    9 => format!("EventEnrollment_{}", object_id.instance),
                    15 => format!("notificationClass_{}", object_id.instance),
                    17 => format!("schedule_{}", object_id.instance),
                    _ => unreachable!("object type was checked above"),
                };
                let descriptor_error = match request.object_type {
                    6 => BacnetObjectLifecycleError::CalendarInvalidDescriptor,
                    9 => BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                    15 => BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
                    17 => BacnetObjectLifecycleError::ScheduleInvalidDescriptor,
                    _ => BacnetObjectLifecycleError::UnsupportedCreator,
                };
                let mut object_name = default_name;
                let mut description = String::new();
                let mut notification_priorities = [1, 2, 3];
                let mut ack_required_mask = 0u8;
                let mut notification_recipients = Vec::new();
                let mut calendar_date_list = Vec::new();
                let mut event_type = None;
                if request.object_type == 9 {
                    for (index, value) in decoded.iter().enumerate() {
                        if value.property_id == 37 {
                            let element_number =
                                u32::try_from(index + 1).unwrap_or(u32::MAX);
                            if event_type.replace(
                                decode_event_enrollment_event_type(value, element_number)?,
                            ).is_some() {
                                return Err(BacnetObjectCreateFailure {
                                    error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                                    first_failed_element_number: element_number,
                                });
                            }
                        }
                    }
                }
                let mut event_parameters = None;
                let mut monitored_reference = None;
                let mut notification_class = None;
                let mut notify_type = None;
                let mut event_enable_mask = None;
                for (index, value) in decoded.iter().enumerate() {
                    // Schedule's full property set is decoded as one typed
                    // descriptor below; do not pass its properties through
                    // the Calendar/EventEnrollment scalar adapter.
                    if request.object_type == 17 {
                        continue;
                    }
                    let element_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                    if value.array_index.is_some() || value.priority.is_some() {
                        return Err(BacnetObjectCreateFailure {
                            error: descriptor_error,
                            first_failed_element_number: element_number,
                        });
                    }
                    match value.property_id {
                        77 | 28 => {
                            if value.values.len() != 1 {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                            let avic_engineering_core::bacnet_application_value::BacnetApplicationValue::CharacterString {
                                encoding,
                                bytes,
                            } = &value.values[0]
                            else {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            };
                            let decoded_text = match *encoding {
                                0 if bytes.is_ascii() => std::str::from_utf8(bytes)
                                    .map(str::to_owned)
                                    .map_err(|_| BacnetObjectCreateFailure {
                                        error: descriptor_error,
                                        first_failed_element_number: element_number,
                                    })?,
                                5 => String::from_utf8(bytes.clone()).map_err(|_| {
                                    BacnetObjectCreateFailure {
                                        error: descriptor_error,
                                        first_failed_element_number: element_number,
                                    }
                                })?,
                                _ => {
                                    return Err(BacnetObjectCreateFailure {
                                        error: descriptor_error,
                                        first_failed_element_number: element_number,
                                    });
                                }
                            };
                            if decoded_text.trim().is_empty() && value.property_id == 77 {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                            if value.property_id == 77 {
                                object_name = decoded_text;
                            } else {
                                description = decoded_text;
                            }
                        }
                        23 if request.object_type == 6 => {
                            calendar_date_list =
                                decode_calendar_date_list(value, element_number)?;
                        }
                        86 if request.object_type == 15 => {
                            notification_priorities =
                                decode_notification_class_priorities(value, element_number)?;
                        }
                        1 if request.object_type == 15 => {
                            ack_required_mask =
                                decode_notification_class_ack_required(value, element_number)?;
                        }
                        102 if request.object_type == 15 => {
                            notification_recipients =
                                decode_notification_class_recipients(value, element_number)?;
                        }
                        37 if request.object_type == 9 => {}
                        83 if request.object_type == 9 => {
                            let parameter_type =
                                decode_event_enrollment_parameter_type(value, element_number)?;
                            if event_type
                                .as_ref()
                                .is_some_and(|configured| *configured != parameter_type)
                            {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                            event_type = Some(parameter_type);
                            if event_parameters.replace(
                                decode_event_enrollment_event_parameters(
                                    value,
                                    parameter_type,
                                    element_number,
                                )?,
                            ).is_some() {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                        }
                        78 if request.object_type == 9 => {
                            if monitored_reference.replace(
                                decode_event_enrollment_object_property_reference(
                                    value,
                                    server_device_instance,
                                    element_number,
                                )?,
                            ).is_some() {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                        }
                        17 if request.object_type == 9 => {
                            if notification_class.replace(
                                decode_event_enrollment_notification_class(value, element_number)?,
                            ).is_some() {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                        }
                        72 if request.object_type == 9 => {
                            if notify_type.replace(
                                decode_event_enrollment_notify_type(value, element_number)?,
                            ).is_some() {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                        }
                        35 if request.object_type == 9 => {
                            if event_enable_mask.replace(
                                decode_event_enrollment_transition_mask(value, element_number)?,
                            ).is_some() {
                                return Err(BacnetObjectCreateFailure {
                                    error: descriptor_error,
                                    first_failed_element_number: element_number,
                                });
                            }
                        }
                        _ => {
                            return Err(BacnetObjectCreateFailure {
                                error: BacnetObjectLifecycleError::InitialValueNotSupported,
                                first_failed_element_number: element_number,
                            });
                        }
                    }
                }
                let component =
                    avic_engineering_core::bacnet_server_contract::BacnetServerComponentBinding {
                        station_id: principal.station_id.clone(),
                        component_id: match request.object_type {
                            6 => format!("bacnet-calendar-{}", object_id.instance),
                            9 => format!("bacnet-event-enrollment-{}", object_id.instance),
                            15 => format!("bacnet-notification-class-{}", object_id.instance),
                            17 => format!("bacnet-schedule-{}", object_id.instance),
                            _ => unreachable!("object type was checked above"),
                        },
                        generation: principal.expected_station_generation,
                    };
                match request.object_type {
                    6 => Ok(BacnetStationObjectCreatePlan::Calendar(
                        avic_engineering_core::bacnet_server_object_lifecycle::BacnetCalendarCreateSpec {

                            object_name,
                            description,
                            component,
                            date_list: calendar_date_list,
                            folder_id: None,
                        },
                    )),
                    9 => {
                        let missing = || BacnetObjectCreateFailure {
                            error: BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
                            first_failed_element_number: 0,
                        };
                        let (monitored_object, monitored_property) =
                            monitored_reference.ok_or_else(missing)?;
                        Ok(BacnetStationObjectCreatePlan::EventEnrollment(
                            avic_engineering_core::bacnet_server_events::BacnetEventEnrollmentDescriptor {
                                id: object_id,
                                object_name,
                                description,
                                component,
                                monitored_object,
                                monitored_property,
                                event_type: event_type.ok_or_else(missing)?,
                                event_parameters: event_parameters.ok_or_else(missing)?,
                                notification_class: notification_class.ok_or_else(missing)?,
                                notify_type: notify_type.ok_or_else(missing)?,
                                // Niagara EventEnrollmentCreator lists 353 in its initial
                                // values but omits it from checkProperties(); BObjectHandler
                                // rejects it before writeInitialValue. Keep descriptor default.
                                event_detection_enable: false,
                                event_enable_mask: event_enable_mask.ok_or_else(missing)?,
                                folder_id: None,
                                revision: 1,
                            },
                        ))
                    }
                    15 => Ok(BacnetStationObjectCreatePlan::NotificationClass(
                        avic_engineering_core::bacnet_server_events::BacnetNotificationClassDescriptor {

                            id: object_id,
                            object_name,
                            description,
                            component,
                            priorities: notification_priorities,
                            ack_required_mask,
                            recipients: notification_recipients,
                            folder_id: None,
                            revision: 1,
                        },
                    )),
                    17 => Ok(BacnetStationObjectCreatePlan::Schedule(Box::new(
                        decode_niagara_schedule_creator(
                            principal,
                            object_id,
                            decoded,
                            server_device_instance,
                        )?,
                    ))),
                    _ => Err(BacnetObjectCreateFailure {
                        error: BacnetObjectLifecycleError::UnsupportedCreator,
                        first_failed_element_number: 0,
                    }),
                }
            },
            move |principal, candidate, event| {
                let transaction_id = stable_bacnet_server_lifecycle_transaction_id(event);
                let store = store
                    .lock()
                    .map_err(|_| "BACnet engineering store lock poisoned".to_owned())?;
                store
                    .commit_bacnet_server_lifecycle(
                        &transaction_id,
                        principal.expected_station_generation,
                        &principal.station_id,
                        candidate,
                        event,
                        &principal.principal_id,
                        &registry,
                    )
                    .map(|_| ())
                    .map_err(|error| format!("BACnet lifecycle transaction failed: {error:?}"))
            },
        )
    }

    /// Install the only permitted point-write path. Without this gateway,
    /// WriteProperty/WPM fail closed with Abort: a Server export-model mutation
    /// alone is never treated as a successful physical point command.
    pub fn with_point_write_dispatcher<Dispatch>(mut self, dispatch: Dispatch) -> Self
    where
        Dispatch: FnMut(
                &mut StationRuntime,
                &TrustedWorkerIngressBinding,
                &BacnetServerRpcRequest,
                &BacnetServerDevice,
                &[BacnetWriteAuditEvent],
                &BacnetWritePrincipal,
            ) -> Result<(), String>
            + Send
            + 'static,
    {
        self.point_write_dispatcher = Some(Box::new(dispatch));
        self
    }

    /// Attach the Station-owned FileStore snapshot resolver. The callback must
    /// resolve the canonical file Ord and return a revision-fenced immutable
    /// snapshot; it must not accept a Worker-supplied path.
    pub fn with_file_snapshot_resolver<Resolve>(mut self, resolve: Resolve) -> Self
    where
        Resolve:
            FnMut(BacnetObjectId) -> Result<BacnetFileContentSnapshot, String> + Send + 'static,
    {
        self.file_snapshot = Some(Box::new(resolve));
        self
    }

    /// Bind AtomicWriteFile authorization to the live peer-registry read lock.
    ///
    /// The registry read guard is deliberately held through the durable FileStore
    /// transaction. A concurrent grant replacement/revocation needs the write
    /// lock and therefore cannot become visible between authorization and commit.
    pub fn with_station_file_store_and_peer_registry<Now, Clock>(
        mut self,
        store: StationBacnetFileStore,
        resources: avic_engineering_core::station_file_resource::StationFileResourceStore,
        registry: std::sync::Arc<
            std::sync::RwLock<crate::bacnet_peer_registry::BacnetPeerRegistry>,
        >,
        now_ms: Now,
        clock: Clock,
    ) -> Self
    where
        Now: Fn() -> u64 + Send + Sync + 'static,
        Clock: FnMut() -> (BacnetCalendarDate, BacnetTime) + Send + 'static,
    {
        let now = std::sync::Arc::new(now_ms);
        let preflight_registry = std::sync::Arc::clone(&registry);
        let preflight_now = std::sync::Arc::clone(&now);
        self.authorize_file_write = Some(Box::new(move |principal, request, binding, object| {
            let guard = preflight_registry
                .read()
                .map_err(|_| "bacnet_peer_registry_lock_poisoned".to_owned())?;
            guard
                .authorize_request_from_binding(
                    principal,
                    request,
                    binding,
                    Some((object.object_type, object.instance)),
                    preflight_now(),
                )
                .map_err(|error| format!("bacnet_file_peer_authorization:{error:?}"))
        }));

        let snapshot_store = store.clone();
        let snapshot_resources = resources.clone();
        let snapshot_device = self.device.clone();
        self.file_snapshot = Some(Box::new(move |object| {
            let descriptor = snapshot_device
                .file_descriptors
                .objects
                .values()
                .find(|descriptor| descriptor.id == object)
                .ok_or_else(|| "BACnet File descriptor not found".to_owned())?;
            let resource = snapshot_resources
                .load(
                    &descriptor.file.station_id,
                    &descriptor.file.file_id,
                    descriptor.file.generation,
                )
                .map_err(|error| format!("canonical Station file load failed: {error:?}"))?;
            let projected = match snapshot_store.load(&descriptor.file) {
                Ok(projected) => projected,
                Err(StationBacnetFileStoreError::NotFound) => {
                    snapshot_store
                        .provision_from_station_resource(&snapshot_resources, descriptor.clone())
                        .map_err(|error| {
                            format!("Station File projection provision failed: {error:?}")
                        })?;
                    snapshot_store.load(&descriptor.file).map_err(|error| {
                        format!("Station File projection load failed: {error:?}")
                    })?
                }
                Err(error) => return Err(format!("Station FileStore load failed: {error:?}")),
            };
            if projected.snapshot.content_revision != resource.revision
                || projected.snapshot.stream_data.as_ref() != Some(&resource.content)
            {
                return Err(
                    "Station File projection is stale relative to canonical Station resource"
                        .to_owned(),
                );
            }
            Ok(projected.snapshot)
        }));

        let commit_registry = std::sync::Arc::clone(&registry);
        let commit_now = std::sync::Arc::clone(&now);
        let atomic_clock = std::sync::Arc::new(std::sync::Mutex::new(clock));
        let commit_clock = std::sync::Arc::clone(&atomic_clock);
        let atomic_store = store.clone();
        let atomic_resources = resources.clone();
        self.file_write_commit = Some(Box::new(
            move |device, principal, request, ingress, snapshot, plan| {
                let binding = match &plan {
                    BacnetFileWritePlan::Stream { binding, .. }
                    | BacnetFileWritePlan::Record { binding, .. } => binding,
                };
                let descriptor = device
                    .file_descriptors
                    .objects
                    .values()
                    .find(|descriptor| descriptor.file == *binding)
                    .ok_or_else(|| "Station BACnet File descriptor binding not found".to_owned())?;
                let object = descriptor.id;

                // Hold this guard until commit_atomic_write returns. Registry
                // replacement/revocation is serialized behind this transaction.
                let registry_guard = commit_registry
                    .read()
                    .map_err(|_| "bacnet_peer_registry_lock_poisoned".to_owned())?;
                registry_guard
                    .authorize_request_from_binding(
                        principal,
                        request,
                        ingress,
                        Some((object.object_type, object.instance)),
                        commit_now(),
                    )
                    .map_err(|error| format!("bacnet_file_peer_authorization:{error:?}"))?;

                let (date, time) = {
                    let mut clock = commit_clock
                        .lock()
                        .map_err(|_| "Station BACnet clock lock poisoned".to_owned())?;
                    clock()
                };
                let candidate = commit_write_file(descriptor, &snapshot, plan.clone(), date, time)
                    .map_err(|error| {
                        format!("Station BACnet File transition rejected: {:?}", error)
                    })?;
                let committed = atomic_store
                    .commit_atomic_write_with_station_resource(
                        &atomic_resources,
                        principal,
                        object,
                        snapshot.content_revision,
                        &plan,
                        candidate,
                    )
                    .map_err(|error| {
                        format!("Station BACnet File transaction failed: {:?}", error)
                    })?;
                drop(registry_guard);
                Ok(committed)
            },
        ));
        let modification_clock = std::sync::Arc::clone(&atomic_clock);
        self.file_modification_clock = Some(Box::new(move || {
            modification_clock
                .lock()
                .map(|mut clock| (*clock)())
                .map_err(|_| "Station BACnet clock lock poisoned".to_owned())
        }));
        self
    }

    /// Attach the Niagara DeviceHandler state machine. The commit callback must
    /// atomically persist the new state, audit event and any restart/backup
    /// outbox intent before the BACnet ACK is returned. Password verification
    /// is delegated to the Station SecretStore; credentials are never audited.
    pub fn with_device_handler<Authorize, VerifyPassword, Commit, Clock>(
        mut self,
        state: BacnetDeviceHandlerState,
        authorize: Authorize,
        verify_password: VerifyPassword,
        commit: Commit,
        clock: Clock,
    ) -> Self
    where
        Authorize: FnMut(&BacnetWritePrincipal, &BacnetDeviceAuthorization) -> Result<(), String>
            + Send
            + 'static,
        VerifyPassword:
            FnMut(&BacnetWritePrincipal, Option<&str>) -> Result<(), String> + Send + 'static,
        Commit: FnMut(
                &BacnetDeviceHandlerState,
                &BacnetDeviceAuditEvent,
                Option<BacnetDeviceIntent>,
            ) -> Result<(), String>
            + Send
            + 'static,
        Clock: FnMut() -> Result<u64, String> + Send + 'static,
    {
        self.device_handler = Some(DeviceHandlerRuntime {
            state,
            authorize: Box::new(authorize),
            verify_password: Box::new(verify_password),
            commit: Box::new(commit),
            clock: Box::new(clock),
            warm_restart_supported: false,
        });
        self
    }

    /// Configure Niagara's platform capability used by DeviceHandler WarmStart.
    /// The safe default is false: WarmStart then follows Niagara's ColdStart fallback.
    pub fn with_warm_restart_support(mut self, supported: bool) -> Self {
        if let Some(handler) = self.device_handler.as_mut() {
            handler.warm_restart_supported = supported;
        }
        self
    }

    /// Attach the Station-owned durable DeviceHandler journal. Recovery is
    /// completed before this dispatcher can receive Server requests; every
    /// transition/audit/outbox record is synced before its BACnet response.
    pub fn with_device_handler_journal<Authorize, VerifyPassword, Clock>(
        self,
        store: Arc<Mutex<BacnetDeviceHandlerJournalStore>>,
        authorize: Authorize,
        verify_password: VerifyPassword,
        clock: Clock,
    ) -> Result<Self, BacnetDeviceHandlerStoreError>
    where
        Authorize: FnMut(&BacnetWritePrincipal, &BacnetDeviceAuthorization) -> Result<(), String>
            + Send
            + 'static,
        VerifyPassword:
            FnMut(&BacnetWritePrincipal, Option<&str>) -> Result<(), String> + Send + 'static,
        Clock: FnMut() -> Result<u64, String> + Send + 'static,
    {
        let state = store
            .lock()
            .map_err(|_| BacnetDeviceHandlerStoreError::Poisoned)?
            .state()
            .clone();
        let durable_store = Arc::clone(&store);
        Ok(self.with_device_handler(
            state,
            authorize,
            verify_password,
            move |state, event, intent| {
                let mut journal = durable_store
                    .lock()
                    .map_err(|_| "Station DeviceHandler journal lock poisoned".to_owned())?;
                if state.generation > journal.state().generation {
                    journal
                        .activate_generation(state.generation, event)
                        .map_err(|error| error.to_string())
                } else {
                    journal
                        .commit(state, event, intent)
                        .map_err(|error| error.to_string())
                }
            },
            clock,
        ))
    }

    pub fn with_atomic_file_write_committer<Commit>(mut self, commit: Commit) -> Self
    where
        Commit: FnMut(
                &BacnetServerDevice,
                &BacnetWritePrincipal,
                &BacnetServerRpcRequest,
                &TrustedWorkerIngressBinding,
                BacnetFileContentSnapshot,
                BacnetFileWritePlan,
            ) -> Result<BacnetFileWriteCommit, String>
            + Send
            + 'static,
    {
        self.file_write_commit = Some(Box::new(commit));
        self
    }

    /// Check every exported Point target against the durable Station LEASE
    /// before a server WriteProperty/WPM can reach the normal service handler.
    /// Stage the validated Server-object transition, submit the linked Station
    /// Point command to Host Owner, and retain the candidate until readback and
    /// the generation-preserving durable projection/audit commit both succeed.
    fn begin_host_point_write(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        now_ns: u64,
    ) -> BacnetServerRpcDispatch {
        let abort = || BacnetServerRpcResponse {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
        };
        if self.durable_point_write_commit.is_none()
            || self.durable_point_write_replay_lookup.is_none()
            || request.rpc_id.len() > 60
            || self.pending_point_writes.contains_key(&request.rpc_id)
        {
            return BacnetServerRpcDispatch::Complete(abort());
        }
        let Some(client) = self
            .host_control_client_slot
            .as_ref()
            .and_then(HostControlClientSlot::client)
        else {
            return BacnetServerRpcDispatch::Complete(abort());
        };

        // Reuse the normal Niagara Server validation path to resolve the
        // exported object, peer grant, typed WriteProperty and candidate model.
        // Intercept the final point-write callback so no synchronous Worker
        // call or premature durable commit can occur on the Station owner.
        let original_device = self.device.clone();
        let captured = Arc::new(Mutex::new(None));
        let capture_target = Arc::clone(&captured);
        let previous_point_writer = self.point_write_dispatcher.take();
        self.point_write_dispatcher = Some(Box::new(
            move |_runtime, _binding, _request, candidate, events, principal| {
                if events.is_empty() || events.len() > 64 {
                    return Err("bacnet_server_write_batch_bounds_rejected".to_owned());
                }
                let mut slot = capture_target
                    .lock()
                    .map_err(|_| "bacnet_server_pending_write_lock_poisoned".to_owned())?;
                if slot.is_some() {
                    return Err("bacnet_server_duplicate_pending_write".to_owned());
                }
                *slot = Some((candidate.clone(), events.to_vec(), principal.clone()));
                // Deliberately stop the synchronous dispatcher before its
                // generic durable_commit and before it publishes self.device.
                Err("bacnet_server_host_write_pending".to_owned())
            },
        ));
        let staged_response = self.dispatch(runtime, request, binding);
        self.point_write_dispatcher = previous_point_writer;

        let staged = captured.lock().ok().and_then(|mut slot| slot.take());
        let Some((candidate, events, principal)) = staged else {
            return BacnetServerRpcDispatch::Complete(staged_response);
        };
        if events.is_empty() || events.len() > 64 {
            return BacnetServerRpcDispatch::Complete(abort());
        }
        let Some(command_id) = stable_bacnet_server_write_command_id(request, &principal, now_ns)
        else {
            return BacnetServerRpcDispatch::Complete(abort());
        };
        let writes: Vec<Value> = if request.service == BacnetServerRpcService::WritePropertyMultiple
        {
            let Some(writes) = request
                .decoded_request
                .get("writes")
                .and_then(Value::as_array)
            else {
                return BacnetServerRpcDispatch::Complete(abort());
            };
            if writes.len() != events.len() || writes.is_empty() || writes.len() > 64 {
                return BacnetServerRpcDispatch::Complete(abort());
            }
            writes.clone()
        } else {
            vec![request.decoded_request.clone()]
        };
        if writes.len() != events.len() {
            return BacnetServerRpcDispatch::Complete(abort());
        }

        let mut host_requests = Vec::with_capacity(events.len());
        let mut item_command_ids = Vec::with_capacity(events.len());
        let mut host_targets = Vec::with_capacity(events.len());
        let mut host_priorities = Vec::with_capacity(events.len());
        for (index, event) in events.iter().enumerate() {
            let item_command_id = format!("{command_id}-{index:02}");
            let mut item_request = request.clone();
            item_request.decoded_request = writes[index].clone();
            let Some(host_request) = host_bacnet_point_write_request(
                runtime,
                binding,
                &item_request,
                &principal,
                event,
                &item_command_id,
                now_ns,
            ) else {
                return BacnetServerRpcDispatch::Complete(abort());
            };
            let Ok(host_priority) = u8::try_from(host_request.priority) else {
                return BacnetServerRpcDispatch::Complete(abort());
            };
            host_targets.push((
                host_request.device_instance,
                host_request.object_type,
                host_request.object_instance,
                host_request.property_id,
            ));
            host_priorities.push(host_priority);
            item_command_ids.push(item_command_id);
            host_requests.push(host_request);
        }
        let Some(event) = events.first() else {
            return BacnetServerRpcDispatch::Complete(abort());
        };
        let replay_result = match self.durable_point_write_replay_lookup.as_mut() {
            Some(lookup) => lookup(&command_id, request, &principal, event),
            None => return BacnetServerRpcDispatch::Complete(abort()),
        };
        match replay_result {
            Ok(Some((device, record))) => {
                let Some(encoded_ack) = bacnet_write_audit_ack_value(&device, &record) else {
                    return BacnetServerRpcDispatch::Complete(abort());
                };
                self.device = device;
                return BacnetServerRpcDispatch::Complete(BacnetServerRpcResponse {
                    schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
                    rpc_id: request.rpc_id.clone(),
                    invoke_id: request.invoke_id,
                    service: request.service,
                    station_generation: request.station_generation,
                    worker_epoch: request.worker_epoch,
                    outcome: BacnetServerRpcOutcome::Ack {
                        encoded_value: encoded_ack,
                    },
                });
            }
            Ok(None) => {}
            Err(_) => return BacnetServerRpcDispatch::Complete(abort()),
        }
        let Some(encoded_ack) = bacnet_write_ack_value(&candidate, event) else {
            return BacnetServerRpcDispatch::Complete(abort());
        };
        let pending = match client.submit_bacnet_point_write_batch_for_principal(host_requests) {
            Ok(pending) => pending,
            Err(_) => return BacnetServerRpcDispatch::Complete(abort()),
        };

        let success_response = BacnetServerRpcResponse {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome: BacnetServerRpcOutcome::Ack {
                encoded_value: encoded_ack,
            },
        };
        self.pending_point_writes.insert(
            request.rpc_id.clone(),
            PendingPointWriteCommit {
                command_id,
                item_command_ids,
                host_targets,
                host_priorities,
                request: request.clone(),
                principal,
                original_device,
                candidate,
                events,
            },
        );
        BacnetServerRpcDispatch::Pending(Box::new(HostBacnetServerWriteContinuation {
            pending,
            response: success_response,
            failure_response: abort(),
        }))
    }

    fn preflight_station_command_authority(
        &mut self,
        runtime: &StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        authority: &CommandAuthorityStore,
        now_ns: u64,
    ) -> Result<(), String> {
        if now_ns == 0
            || request.station_generation != runtime.generation()
            || request.worker_epoch != binding.epoch()
        {
            return Err("bacnet_command_authority_fence_mismatch".to_owned());
        }
        let principal = (self.resolve_principal)(request, binding)?;
        if principal.station_id != runtime.station_id()
            || principal.expected_station_generation != runtime.generation()
            || principal.lease_epoch != binding.epoch()
        {
            return Err("bacnet_command_authority_principal_fence_mismatch".to_owned());
        }

        let service_name = match &request.service {
            BacnetServerRpcService::WriteProperty => "write_property",
            BacnetServerRpcService::WritePropertyMultiple => "write_property_multiple",
            _ => return Ok(()),
        };
        let mut decoded = request.decoded_request.clone();
        let Some(fields) = decoded.as_object_mut() else {
            return Err("bacnet_command_authority_invalid_write_payload".to_owned());
        };
        fields.insert("service".to_owned(), Value::String(service_name.to_owned()));
        let service_request: BacnetServerServiceRequest = serde_json::from_value(decoded)
            .map_err(|_| "bacnet_command_authority_invalid_write_payload".to_owned())?;
        service_request
            .validate_bounds()
            .map_err(|_| "bacnet_command_authority_write_bounds_rejected".to_owned())?;

        let writes: Vec<(
            BacnetObjectId,
            u32,
            Option<u32>,
            avic_engineering_core::bacnet_server_contract::BacnetServerValue,
            Option<u8>,
        )> = match service_request {
            BacnetServerServiceRequest::WriteProperty {
                object,
                property_id,
                array_index,
                value,
                priority,
            } => vec![(object, property_id, array_index, value, priority)],
            BacnetServerServiceRequest::WritePropertyMultiple { writes } => writes
                .into_iter()
                .map(|write| {
                    (
                        write.object,
                        write.property_id,
                        write.array_index,
                        write.value,
                        write.priority,
                    )
                })
                .collect(),
            _ => return Err("bacnet_command_authority_service_mismatch".to_owned()),
        };

        for (object_id, property_id, array_index, value, requested_priority) in writes {
            if requested_priority.is_some_and(|priority| !(1..=16).contains(&priority))
                || array_index.is_some()
            {
                return Err("bacnet_command_authority_priority_or_array_denied".to_owned());
            }
            let exported = self
                .device
                .export_table
                .get(object_id)
                .map_err(|_| "bacnet_command_authority_export_object_missing".to_owned())?;
            if exported.point.station_id != runtime.station_id()
                || exported.point.generation != runtime.generation()
                || exported.point.point_id.trim().is_empty()
            {
                return Err("bacnet_command_authority_point_binding_mismatch".to_owned());
            }
            let point = runtime
                .bacnet_point_command_snapshot(&exported.point.point_id, now_ns, 5_000_000_000)
                .ok_or_else(|| "bacnet_command_authority_point_snapshot_unavailable".to_owned())?;
            // Niagara keeps the exported Server Object identity separate from
            // the linked Station Point's BacnetProxyExt target. The incoming
            // object_id selects the export binding above; the signed ProxyExt
            // selects the physical BACnet device/object/property dispatched by
            // the Host point-write pipeline. Never compare the export object's
            // instance/type to the downstream controller address.
            // If the APDU omitted priority, use the linked ProxyExt's configured
            // write_priority for the physical command. The Server object's own
            // Priority_Array still records BACnet's omitted-priority default 16.
            let priority = effective_bacnet_proxy_write_priority(
                requested_priority,
                point.proxy.write_priority,
            )
            .ok_or_else(|| "bacnet_command_authority_priority_or_array_denied".to_owned())?;
            if property_id != 85
                || point.station_id != runtime.station_id()
                || point.generation != runtime.generation()
                || point.point_id != exported.point.point_id
                || point.proxy.property_id != 85
                || !point.matches_bacnet_target(
                    u64::from(point.proxy.device_instance),
                    u64::from(point.proxy.object_type),
                    u64::from(point.proxy.object_instance),
                    u64::from(point.proxy.property_id),
                    u64::from(priority),
                )
                || !point.contract.writable
                || !point.contract.quality_good
                || !point.contract.fresh
            {
                return Err("bacnet_command_authority_point_contract_denied".to_owned());
            }

            let operation = if matches!(
                &value,
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Null
            ) {
                "relinquish"
            } else {
                "write"
            };
            let value_matches_contract = match (&value, point.contract.data_type) {
                (avic_engineering_core::bacnet_server_contract::BacnetServerValue::Null, _) => {
                    operation == "relinquish"
                }
                (
                    avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(value),
                    crate::command_admission::PointDataType::Number,
                ) => value.is_finite(),
                (
                    avic_engineering_core::bacnet_server_contract::BacnetServerValue::Boolean(_),
                    crate::command_admission::PointDataType::Boolean,
                ) => true,
                (
                    avic_engineering_core::bacnet_server_contract::BacnetServerValue::Signed(_),
                    crate::command_admission::PointDataType::Signed,
                ) => true,
                (
                    avic_engineering_core::bacnet_server_contract::BacnetServerValue::Unsigned(_),
                    crate::command_admission::PointDataType::Unsigned,
                ) => true,
                _ => false,
            };
            let numeric_value = match value {
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Real(value) => {
                    Some(value)
                }
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Signed(value) => {
                    Some(f64::from(value))
                }
                avic_engineering_core::bacnet_server_contract::BacnetServerValue::Unsigned(
                    value,
                ) => Some(f64::from(value)),
                _ => None,
            };
            if !value_matches_contract
                || numeric_value.is_some_and(|value| {
                    !value.is_finite()
                        || point
                            .contract
                            .minimum
                            .is_some_and(|minimum| value < minimum)
                        || point
                            .contract
                            .maximum
                            .is_some_and(|maximum| value > maximum)
                })
                || !point.contract.interlocks_permissive
            {
                return Err("bacnet_command_authority_point_validation_denied".to_owned());
            }
            let snapshot = authority.admission_snapshot_for_principal(
                &principal.principal_id,
                &exported.point.point_id,
                operation,
                now_ns,
            );
            let lease = snapshot
                .lease
                .ok_or_else(|| "bacnet_command_authority_lease_missing_or_expired".to_owned())?;
            if snapshot.generation != runtime.generation()
                || snapshot.fencing_epoch != binding.epoch()
                || lease.principal_id != principal.principal_id
                || lease.station_id != runtime.station_id()
                || lease.generation != runtime.generation()
                || lease.fencing_epoch != binding.epoch()
                || lease.expires_at_ns <= now_ns
                || !lease.point_scope.contains(&exported.point.point_id)
                || !lease.operations.contains(operation)
                || (operation == "write" && !lease.allowed_bacnet_priorities.contains(&priority))
            {
                return Err("bacnet_command_authority_lease_scope_denied".to_owned());
            }
            // Existing ownership is resolved by the Point Write Gateway, which
            // performs the Station ARB transfer/acquire transaction. The preflight
            // must not reject every legitimate owner (or bypass preemption rules).
            if operation == "relinquish" {
                let owner = snapshot.owner.as_ref().ok_or_else(|| {
                    "bacnet_command_authority_relinquish_owner_missing".to_owned()
                })?;
                if owner.point_id != exported.point.point_id
                    || owner.principal_id != principal.principal_id
                    || owner.priority != priority
                    || owner.generation != runtime.generation()
                    || owner.fencing_epoch != binding.epoch()
                {
                    return Err("bacnet_command_authority_relinquish_owner_denied".to_owned());
                }
            }
        }
        Ok(())
    }
}

impl BacnetServerRpcDispatcher for BacnetServerRuntimeDispatcher {
    fn bind_host_control_client_slot(
        &mut self,
        slot: HostControlClientSlot,
    ) -> Result<(), &'static str> {
        // The production composition root supplies the canonical shared slot.
        // Replace any builder-time slot so Station and Host cannot diverge.
        self.host_control_client_slot = Some(slot);
        Ok(())
    }

    fn tick_with_clock(&mut self, runtime: &mut StationRuntime, now_monotonic_ms: u64) {
        self.tick(runtime);
        self.publish_station_point_publications(runtime, now_monotonic_ms);
    }

    fn tick(&mut self, runtime: &mut StationRuntime) {
        let Some(handler) = self.device_handler.as_mut() else {
            return;
        };
        if handler.state.generation > runtime.generation() {
            return;
        }
        if handler.state.generation < runtime.generation() {
            let previous = handler.state.clone();
            let event = BacnetDeviceAuditEvent {
                generation: runtime.generation(),
                principal_id: "station-runtime".to_owned(),
                peer_id: "local".to_owned(),
                operation: "device_handler_generation_activated".to_owned(),
                outcome: "accepted".to_owned(),
                reason:
                    "Station generation advanced; stale communication and backup sessions fenced"
                        .to_owned(),
            };
            if handler
                .state
                .activate_generation(runtime.generation())
                .is_err()
                || (handler.commit)(&handler.state, &event, None).is_err()
            {
                handler.state = previous;
                return;
            }
        }
        let previous = handler.state.clone();
        let now = match (handler.clock)() {
            Ok(value) => value,
            Err(_) => return,
        };
        if handler.state.expire_communication_control(now) {
            let event = BacnetDeviceAuditEvent {
                generation: runtime.generation(),
                principal_id: "station-runtime".to_owned(),
                peer_id: "local".to_owned(),
                operation: "device_communication_auto_enable".to_owned(),
                outcome: "accepted".to_owned(),
                reason: "DCC duration elapsed; communications re-enabled".to_owned(),
            };
            if (handler.commit)(&handler.state, &event, None).is_err() {
                handler.state = previous;
            }
        }
        runtime.set_bacnet_device_communication_state(handler.state.communication.clone());
    }

    fn dispatch(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
    ) -> BacnetServerRpcResponse {
        let response = |outcome| BacnetServerRpcResponse {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome,
        };

        if request.validate().is_err()
            || runtime.state() != crate::station_runtime::StationRuntimeState::Running
            || request.station_generation != runtime.generation()
            || request.station_generation != binding.generation()
            || request.worker_epoch != binding.epoch()
        {
            return response(BacnetServerRpcOutcome::Abort { reason: 0 });
        }

        self.tick(runtime);

        // Resolve a BACnet/IP source endpoint to a configured Station principal.
        // The resolver must check the current peer map and Supervisor lease.
        let principal = match (self.resolve_principal)(request, binding) {
            Ok(principal)
                if principal.station_id == runtime.station_id()
                    && principal.expected_station_generation == runtime.generation()
                    && principal.lease_epoch == binding.epoch() =>
            {
                principal
            }
            _ => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
        };
        if (self.authorize_peer)(&principal, request).is_err() {
            return response(BacnetServerRpcOutcome::Error {
                error_class: 2,
                error_code: 40,
            });
        }
        let Some(authorize) = self.authorize_peer_with_binding.as_mut() else {
            // The legacy peer callback does not receive the live lease binding
            // or the complete target-object set. It is not sufficient to admit
            // a server APDU; absence of the binding-aware stage is fail-closed.
            return response(BacnetServerRpcOutcome::Error {
                error_class: 2,
                error_code: 40,
            });
        };
        // Derive the complete target set from the service-specific decoded
        // payload before invoking the binding-aware peer authorizer. A
        // malformed or unresolved object target must never degrade into
        // a service-only authorization decision.
        let objects =
            match crate::bacnet_peer_registry::BacnetPeerRegistry::request_objects(request) {
                Ok(objects) => objects,
                Err(_) => {
                    return response(BacnetServerRpcOutcome::Error {
                        error_class: 2,
                        error_code: 40,
                    });
                }
            };
        if authorize(&principal, request, binding, &objects).is_err() {
            return response(BacnetServerRpcOutcome::Error {
                error_class: 2,
                error_code: 40,
            });
        }

        if let Some(handler) = self.device_handler.as_ref() {
            if !handler.state.communication.permits_communication()
                && !matches!(
                    request.service,
                    BacnetServerRpcService::DeviceCommunicationControl
                        | BacnetServerRpcService::ReinitializeDevice
                )
            {
                return response(BacnetServerRpcOutcome::Silence);
            }
        }

        if matches!(
            request.service,
            BacnetServerRpcService::DeviceCommunicationControl
                | BacnetServerRpcService::ReinitializeDevice
        ) {
            let Some(handler) = self.device_handler.as_mut() else {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            };
            return dispatch_device_handler(handler, runtime, request, &principal);
        }

        if request.service == BacnetServerRpcService::CreateObject {
            let apdu_request = match serde_json::from_value::<BacnetCreateObjectApduRequest>(
                request.decoded_request.clone(),
            ) {
                Ok(value) => value,
                Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
            };
            if apdu_request.initial_values.len() > BACNET_CREATE_OBJECT_MAX_INITIAL_VALUES {
                return response(BacnetServerRpcOutcome::CreateObjectError {
                    error_class: 2,
                    error_code: 9,
                    first_failed_element_number: u32::try_from(
                        BACNET_CREATE_OBJECT_MAX_INITIAL_VALUES + 1,
                    )
                    .unwrap_or(u32::MAX),
                });
            }
            if apdu_request.duplicate_initial_value_target().is_some()
                || apdu_request.initial_values.iter().any(|value| {
                    value.application_data_hex.is_empty()
                        || value.application_data_hex.len()
                            > avic_engineering_core::bacnet_application_value::MAX_APPLICATION_VALUE_BYTES * 2
                        || value.application_data_hex.len() % 2 != 0
                        || !value
                            .application_data_hex
                            .bytes()
                            .all(|byte| byte.is_ascii_hexdigit())
                        || value
                            .priority
                            .is_some_and(|priority| !(1..=16).contains(&priority))
                })
            {
                return response(BacnetServerRpcOutcome::Reject { reason: 4 });
            }
            // Instance range validation belongs to the typed Creator stage:
            // Niagara resolves type/policy/Creator and checks duplicate IDs
            // before createObject() enforces the maximum instance number.
            // Niagara BObjectHandler checks ObjectTypeList before the
            // createEnabled gate. Unknown standard object types therefore
            // remain Unsupported_Object_Type even while dynamic creation is
            // disabled; known types without a registered Creator are mapped
            // to Dynamic_Creation_Not_Supported only after the policy gate.
            if let Err(error) =
                validate_create_object_type(self.object_lifecycle_policy, apdu_request.object_type)
            {
                return response(map_object_lifecycle_error(error));
            }
            if resolve_creator_kind(apdu_request.object_type).is_err() {
                return response(map_object_lifecycle_error(
                    BacnetObjectLifecycleError::UnsupportedCreator,
                ));
            }
            let Some(authorize) = self.authorize_object_create.as_mut() else {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            };
            if authorize(
                &principal,
                apdu_request.object_type,
                apdu_request.requested_instance,
            )
            .is_err()
            {
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 2,
                    error_code: 40,
                });
            }
            let Some(create) = self.object_create_manager.as_mut() else {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            };
            let mut candidate = self.device.clone();
            let created = match create(
                &mut candidate,
                &principal,
                &apdu_request,
                self.object_lifecycle_policy,
            ) {
                Ok(object) => object,
                Err(error) => {
                    if error.first_failed_element_number as usize
                        > apdu_request.initial_values.len()
                    {
                        return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                    }
                    return response(map_object_create_failure(error));
                }
            };
            if created.object_type != apdu_request.object_type
                || apdu_request
                    .requested_instance
                    .is_some_and(|instance| instance != created.instance)
                || !candidate.object_list().contains(&created)
                || candidate.validate().is_err()
            {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            }
            let event = BacnetObjectLifecycleAuditEvent {
                principal_id: principal.principal_id.clone(),
                station_id: principal.station_id.clone(),
                station_generation: principal.expected_station_generation,
                lease_epoch: principal.lease_epoch,
                peer_id: request.peer_id(),
                operation: BacnetObjectLifecycleOperation::Create,
                object: created,
                outcome: "accepted".to_owned(),
                reason: format!(
                    "BACnet CreateObject committed by Station typed Creator manager; rpc_id={}",
                    request.rpc_id
                ),
            };
            let commit_result =
                if let Some(commit) = self.contextual_object_lifecycle_commit.as_mut() {
                    commit(&principal, &candidate, &event)
                } else if let Some(commit) = self.object_lifecycle_commit.as_mut() {
                    commit(&candidate, &event)
                } else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
            if commit_result.is_err() {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            }
            self.device = candidate;
            return response(BacnetServerRpcOutcome::Ack {
                encoded_value: serde_json::json!({
                    "object_type": created.object_type,
                    "instance": created.instance,
                }),
            });
        }

        if request.service == BacnetServerRpcService::DeleteObject {
            let apdu_request = match serde_json::from_value::<DeleteObjectApduRequest>(
                request.decoded_request.clone(),
            ) {
                Ok(value) => value,
                Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
            };
            if apdu_request.object.validate().is_err() {
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 1,
                    error_code: 37,
                });
            }
            // Match Niagara's first two DeleteObject gates before
            // object lookup or Deletor resolution. Authorization remains an
            // additional Station security gate before candidate mutation.
            if !self.object_lifecycle_policy.delete_enabled {
                return response(map_object_lifecycle_error(
                    BacnetObjectLifecycleError::DeleteDisabled,
                ));
            }
            if apdu_request.object.object_type == 8 {
                return response(map_object_lifecycle_error(
                    BacnetObjectLifecycleError::DeviceObjectNotDeletable,
                ));
            }
            let Some(authorize) = self.authorize_object_lifecycle.as_mut() else {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            };
            if authorize(
                &principal,
                apdu_request.object,
                BacnetObjectLifecycleOperation::Delete,
            )
            .is_err()
            {
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 2,
                    error_code: 40,
                });
            }
            let mut candidate = self.device.clone();
            if let Err(error) = delete_managed_object(
                &mut candidate,
                self.object_lifecycle_policy,
                apdu_request.object,
            ) {
                return response(map_object_lifecycle_error(error));
            }
            let event = BacnetObjectLifecycleAuditEvent {
                principal_id: principal.principal_id.clone(),
                station_id: principal.station_id.clone(),
                station_generation: principal.expected_station_generation,
                lease_epoch: principal.lease_epoch,
                peer_id: request.peer_id(),
                operation: BacnetObjectLifecycleOperation::Delete,
                object: apdu_request.object,
                outcome: "accepted".to_owned(),
                reason: format!(
                    "BACnet DeleteObject committed by Station lifecycle manager; rpc_id={}",
                    request.rpc_id
                ),
            };
            let commit_result =
                if let Some(commit) = self.contextual_object_lifecycle_commit.as_mut() {
                    commit(&principal, &candidate, &event)
                } else if let Some(commit) = self.object_lifecycle_commit.as_mut() {
                    commit(&candidate, &event)
                } else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
            if commit_result.is_err() {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            }
            self.device = candidate;
            return response(BacnetServerRpcOutcome::Ack {
                encoded_value: serde_json::json!({}),
            });
        }

        if matches!(
            request.service,
            BacnetServerRpcService::SubscribeCov | BacnetServerRpcService::SubscribeCovProperty
        ) {
            let subscribe = match serde_json::from_value::<CovSubscribeApduRequest>(
                request.decoded_request.clone(),
            ) {
                Ok(value) => value,
                Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
            };
            let monitored_object = subscribe.monitored_object;
            let property = if request.service == BacnetServerRpcService::SubscribeCov {
                BacnetCovPropertyReference::PRESENT_VALUE
            } else {
                let Some(property_id) = subscribe.property_id else {
                    return response(BacnetServerRpcOutcome::Reject { reason: 4 });
                };
                BacnetCovPropertyReference {
                    property_id,
                    array_index: subscribe.array_index,
                }
            };
            let subscriber = BacnetCovSubscriber {
                address: request.source.clone(),
                port: request.source_port,
                process_id: subscribe.subscriber_process_id,
            };
            let now = self
                .current_monotonic_ms
                .unwrap_or_else(cov_monotonic_now_ms);
            // Niagara cancellation is idempotent: acknowledge even if the
            // exported object has already disappeared or the subscription is
            // no longer present. Do not make cancellation depend on export lookup.
            if subscribe.cancellation {
                return match runtime.cancel_bacnet_cov(subscriber, monitored_object, property, now)
                {
                    Ok(_) => response(BacnetServerRpcOutcome::Ack {
                        encoded_value: serde_json::json!({}),
                    }),
                    Err(_) => response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                };
            }
            if self.device.export_table.get(monitored_object).is_err() {
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 1,
                    error_code: 31,
                });
            }
            if property != BacnetCovPropertyReference::PRESENT_VALUE {
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 1,
                    error_code: 32,
                });
            }
            let cov_request = BacnetCovSubscribeRequest {
                subscriber: subscriber.clone(),
                monitored_object,
                monitored_property: property,
                confirmed_notifications: subscribe.confirmed_notifications,
                lifetime_seconds: subscribe.lifetime_seconds,
                cov_increment: subscribe.cov_increment,
            };
            return match runtime.subscribe_bacnet_cov(cov_request, now) {
                Ok((key, revision)) => {
                    if let Err(error) =
                        self.publish_initial_cov_for_export(runtime, monitored_object, now)
                    {
                        if runtime
                            .cancel_bacnet_cov(subscriber, monitored_object, property, now)
                            .is_err()
                        {
                            runtime.fault_owner();
                        }
                        eprintln!("BACnet Server initial COV publication failed: {error}");
                        return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                    }
                    response(BacnetServerRpcOutcome::Ack {
                        encoded_value: serde_json::json!({
                            "subscription_key": key,
                            "subscription_revision": revision,
                        }),
                    })
                }
                Err(_) => response(BacnetServerRpcOutcome::Error {
                    error_class: 5,
                    error_code: 0,
                }),
            };
        }

        if request.service == BacnetServerRpcService::ReadRange {
            let read_request = match serde_json::from_value::<BacnetHistoryReadRangeRequest>(
                request.decoded_request.clone(),
            ) {
                Ok(value) => value,
                Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
            };
            return match runtime.read_bacnet_history_range(read_request) {
                Ok(ack) => match serde_json::to_value(ack) {
                    Ok(value) => response(BacnetServerRpcOutcome::Ack {
                        encoded_value: value,
                    }),
                    Err(_) => response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                },
                Err(StationHistoryError::History(BacnetHistoryError::UnknownBuffer)) => {
                    response(BacnetServerRpcOutcome::Error {
                        error_class: 1,
                        error_code: 31,
                    })
                }
                Err(StationHistoryError::History(BacnetHistoryError::UnsupportedRangeType)) => {
                    response(BacnetServerRpcOutcome::Reject { reason: 6 })
                }
                Err(StationHistoryError::History(
                    BacnetHistoryError::InvalidReadRange | BacnetHistoryError::InvalidTimestamp,
                )) => response(BacnetServerRpcOutcome::Error {
                    error_class: 5,
                    error_code: 0,
                }),
                Err(_) => response(BacnetServerRpcOutcome::Abort { reason: 0 }),
            };
        }

        let service_name = match request.service {
            BacnetServerRpcService::ReadProperty => "read_property",
            BacnetServerRpcService::ReadPropertyMultiple => "read_property_multiple",
            BacnetServerRpcService::WriteProperty => "write_property",
            BacnetServerRpcService::WritePropertyMultiple => "write_property_multiple",
            BacnetServerRpcService::ReadRange => "read_range",
            BacnetServerRpcService::AtomicReadFile => {
                let file_request = match serde_json::from_value::<BacnetFileReadRequest>(
                    request.decoded_request.clone(),
                ) {
                    Ok(value) => value,
                    Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
                };
                let object = match file_request {
                    BacnetFileReadRequest::Stream { object, .. }
                    | BacnetFileReadRequest::Record { object, .. } => object,
                };
                let Some(resolve_snapshot) = self.file_snapshot.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let snapshot = match resolve_snapshot(object) {
                    Ok(snapshot) => snapshot,
                    Err(_) => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                };
                // Match AtomicWriteFile's Station fence: never serve bytes from
                // a stale descriptor/FileStore snapshot after redeployment.
                if !bacnet_file_snapshot_matches_station(
                    &snapshot,
                    runtime.station_id(),
                    runtime.generation(),
                ) {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                if let Some(handler) = self.device_handler.as_mut() {
                    if note_backup_file_communication(handler, request, &principal).is_err() {
                        return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                    }
                }
                return match read_file(&self.device, &snapshot, file_request) {
                    Ok(ack) => match serde_json::to_value(ack) {
                        Ok(value) => response(BacnetServerRpcOutcome::Ack {
                            encoded_value: value,
                        }),
                        Err(_) => response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                    },
                    Err(error) => response(map_file_read_error(error)),
                };
            }
            BacnetServerRpcService::SubscribeCov => unreachable!("handled above"),
            BacnetServerRpcService::SubscribeCovProperty => unreachable!("handled above"),
            BacnetServerRpcService::DeviceCommunicationControl => unreachable!("handled above"),
            BacnetServerRpcService::ReinitializeDevice => unreachable!("handled above"),
            BacnetServerRpcService::DeleteObject => unreachable!("handled above"),
            BacnetServerRpcService::CreateObject => unreachable!("handled above"),
            BacnetServerRpcService::AtomicWriteFile => {
                let apdu_request = match serde_json::from_value::<AtomicWriteFileApduRequest>(
                    request.decoded_request.clone(),
                ) {
                    Ok(value) => value,
                    Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
                };
                let object = match &apdu_request {
                    AtomicWriteFileApduRequest::Stream { object, .. }
                    | AtomicWriteFileApduRequest::Record { object, .. } => *object,
                };
                let Some(resolve_snapshot) = self.file_snapshot.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let snapshot = match resolve_snapshot(object) {
                    Ok(snapshot) => snapshot,
                    Err(_) => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                };
                if snapshot.binding.station_id != runtime.station_id()
                    || snapshot.binding.generation != runtime.generation()
                {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                // Niagara updates backup communication after resolving the
                // configured File object and before validating access/range.
                if let Some(handler) = self.device_handler.as_mut() {
                    if note_backup_file_communication(handler, request, &principal).is_err() {
                        return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                    }
                }
                let file_request = match apdu_request {
                    AtomicWriteFileApduRequest::Stream {
                        object,
                        start_position,
                        file_data,
                    } => BacnetFileWriteRequest::Stream {
                        object,
                        start_position,
                        file_data,
                        expected_content_revision: snapshot.content_revision,
                    },
                    AtomicWriteFileApduRequest::Record {
                        start_record,
                        file_record_data,
                        ..
                    } => {
                        // Consume the decoded record fields explicitly: the
                        // Niagara FileHandler rejects Record Access before
                        // touching the file, but malformed record payloads
                        // must still be fully decoded and bounded by serde.
                        let _record_request = (start_record, file_record_data);
                        return response(BacnetServerRpcOutcome::Error {
                            error_class: 5,
                            error_code: 10,
                        });
                    }
                };
                let plan = match prepare_write_file(&self.device, &snapshot, file_request) {
                    Ok(plan) => plan,
                    Err(error) => return response(map_file_write_error(error)),
                };
                let Some(authorize_file_write) = self.authorize_file_write.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                if authorize_file_write(&principal, request, binding, object).is_err() {
                    return response(BacnetServerRpcOutcome::Error {
                        error_class: 2,
                        error_code: 40,
                    });
                }
                let start_position = match &plan {
                    BacnetFileWritePlan::Stream { start_position, .. } => *start_position,
                    BacnetFileWritePlan::Record { .. } => {
                        return response(BacnetServerRpcOutcome::Error {
                            error_class: 5,
                            error_code: 10,
                        });
                    }
                };
                // No network ACK until the Station adapter has committed the
                // content, descriptor revision and audit record durably.
                let Some(commit_file) = self.file_write_commit.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let committed =
                    match commit_file(&self.device, &principal, request, binding, snapshot, plan) {
                        Ok(committed) => committed,
                        Err(_) => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                    };
                if committed.snapshot.binding.station_id != runtime.station_id()
                    || committed.snapshot.binding.generation != runtime.generation()
                    || committed.descriptor.file != committed.snapshot.binding
                    || committed.descriptor.content_revision != committed.snapshot.content_revision
                {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                let Some((_, current)) = self
                    .device
                    .file_descriptors
                    .objects
                    .iter_mut()
                    .find(|(_, descriptor)| descriptor.id == object)
                else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                *current = committed.descriptor.clone();
                let ack = serde_json::json!({
                    "object": object,
                    "file_start_position": start_position,
                    "content_revision": committed.snapshot.content_revision,
                });
                return response(BacnetServerRpcOutcome::Ack { encoded_value: ack });
            }
        };
        let mut decoded = request.decoded_request.clone();
        let Some(fields) = decoded.as_object_mut() else {
            return response(BacnetServerRpcOutcome::Reject { reason: 4 });
        };
        fields.insert("service".to_owned(), Value::String(service_name.to_owned()));
        let service_request = match serde_json::from_value::<BacnetServerServiceRequest>(decoded) {
            Ok(service_request) if service_request.validate_bounds().is_ok() => service_request,
            _ => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
        };

        // Niagara reads these four TrendLog properties from the live
        // history extension, not from the static export descriptor.
        if let BacnetServerServiceRequest::ReadProperty {
            object,
            property_id,
            array_index: None,
        } = &service_request
        {
            if object.object_type == 20 {
                if let Ok(status) =
                    runtime.bacnet_history_status(object.object_type, object.instance)
                {
                    if let Some(value) = live_trend_log_property_value(*property_id, &status) {
                        let ack = BacnetReadPropertyAck {
                            object: *object,
                            property_id: *property_id,
                            array_index: None,
                            value,
                        };
                        return match serde_json::to_value(BacnetServerServiceAck::ReadProperty(ack))
                        {
                            Ok(value) => response(BacnetServerRpcOutcome::Ack {
                                encoded_value: value,
                            }),
                            Err(_) => response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                        };
                    }
                }
            }
        }

        if let BacnetServerServiceRequest::WriteProperty {
            object,
            property_id,
            array_index,
            value,
            ..
        } = service_request.clone()
        {
            if self
                .device
                .file_descriptors
                .objects
                .values()
                .any(|file| file.id == object)
            {
                let Some(resolve_snapshot) = self.file_snapshot.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let snapshot = match resolve_snapshot(object) {
                    Ok(snapshot)
                        if snapshot.binding.station_id == runtime.station_id()
                            && snapshot.binding.generation == runtime.generation() =>
                    {
                        snapshot
                    }
                    _ => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                };
                let Some(clock) = self.file_modification_clock.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let modification = match clock() {
                    Ok(modification) => modification,
                    Err(_) => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                };
                let Some(authorize_file_write) = self.authorize_file_write.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let mut audit_event = None;
                let candidate = match write_file_descriptor_property(
                    &self.device,
                    &snapshot,
                    &principal,
                    BacnetFileDescriptorWriteRequest {
                        object,
                        property_id,
                        array_index,
                        value,
                    },
                    modification,
                    |authorization| {
                        authorize_file_write(&principal, request, binding, authorization.object)
                    },
                    |event| {
                        audit_event = Some(event.clone());
                        Ok(())
                    },
                ) {
                    Ok(candidate) => candidate,
                    Err(error) => return response(map_file_descriptor_write_error(error)),
                };
                let Some(event) = audit_event else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let Some(commit_descriptor) = self.file_descriptor_write_commit.as_mut() else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                let committed = match commit_descriptor(
                    &principal,
                    snapshot.content_revision,
                    candidate,
                    event,
                ) {
                    Ok(committed) => committed,
                    Err(_) => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
                };
                if committed.snapshot.binding.station_id != runtime.station_id()
                    || committed.snapshot.binding.generation != runtime.generation()
                    || committed.descriptor.file != committed.snapshot.binding
                    || committed.descriptor.content_revision != committed.snapshot.content_revision
                {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                let Some((_, current)) = self
                    .device
                    .file_descriptors
                    .objects
                    .iter_mut()
                    .find(|(_, descriptor)| descriptor.id == object)
                else {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                };
                *current = committed.descriptor.clone();
                return response(BacnetServerRpcOutcome::Ack {
                    encoded_value: serde_json::json!({
                        "service_ack": "file_descriptor_write_property",
                        "object": object,
                        "property_id": property_id,
                        "content_revision": committed.snapshot.content_revision,
                    }),
                });
            }
        }

        // File descriptor WriteProperty has a dedicated Station FileStore
        // transaction above. WPM currently commits only the point export table;
        // never let a File item fall through that path and ACK without persisting
        // its descriptor/content/audit envelope atomically.
        if let BacnetServerServiceRequest::WritePropertyMultiple { writes } = &service_request {
            if writes.iter().any(|write| {
                self.device
                    .file_descriptors
                    .objects
                    .values()
                    .any(|descriptor| descriptor.id == write.object)
            }) {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            }
        }

        let is_write = matches!(
            service_request,
            BacnetServerServiceRequest::WriteProperty { .. }
                | BacnetServerServiceRequest::WritePropertyMultiple { .. }
        );
        let mut candidate = self.device.clone();
        let mut audit_events = Vec::new();
        let dispatch_result = dispatch_server_service(
            &mut candidate,
            &principal,
            service_request,
            |authorization| (self.authorize_write)(authorization),
            |events| {
                audit_events = events.to_vec();
                Ok(())
            },
        );
        let mut ack = match dispatch_result {
            Ok(ack) => ack,
            Err(error) => return response(map_service_error(error)),
        };
        update_live_trend_log_rpm_values(&mut ack, runtime);

        if is_write {
            if audit_events.is_empty() {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            }
            let Some(dispatch_point_write) = self.point_write_dispatcher.as_mut() else {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            };
            if dispatch_point_write(
                runtime,
                binding,
                request,
                &candidate,
                &audit_events,
                &principal,
            )
            .is_err()
                || (self.durable_commit)(&candidate, &audit_events).is_err()
            {
                return response(BacnetServerRpcOutcome::Abort { reason: 0 });
            }
            self.device = candidate;
        }
        match serialize_bacnet_server_ack(&ack, &self.device) {
            Ok(value) => response(BacnetServerRpcOutcome::Ack {
                encoded_value: value,
            }),
            Err(_) => response(BacnetServerRpcOutcome::Abort { reason: 0 }),
        }
    }

    fn begin_dispatch_with_command_authority(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        authority: Option<&CommandAuthorityStore>,
        now_ns: u64,
    ) -> BacnetServerRpcDispatch {
        let abort = || BacnetServerRpcResponse {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
        };
        if matches!(
            request.service,
            BacnetServerRpcService::WriteProperty | BacnetServerRpcService::WritePropertyMultiple
        ) {
            let Some(authority) = authority else {
                return BacnetServerRpcDispatch::Complete(abort());
            };
            if self
                .preflight_station_command_authority(runtime, request, binding, authority, now_ns)
                .is_err()
            {
                return BacnetServerRpcDispatch::Complete(abort());
            }
            let Some(gate) = self.command_authority_preflight_gate.as_ref().cloned() else {
                return BacnetServerRpcDispatch::Complete(abort());
            };
            gate.store(true, Ordering::Release);
            let _gate_reset = CommandAuthorityPreflightGateReset(gate);
            return self.begin_host_point_write(runtime, request, binding, now_ns);
        }
        BacnetServerRpcDispatch::Complete(
            self.dispatch_with_command_authority(runtime, request, binding, authority, now_ns),
        )
    }

    fn abandon_pending(&mut self, _runtime: &mut StationRuntime, request: &BacnetServerRpcRequest) {
        self.pending_point_writes.remove(&request.rpc_id);
    }

    fn complete_pending(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        mut response: BacnetServerRpcResponse,
    ) -> BacnetServerRpcResponse {
        let abort = || BacnetServerRpcResponse {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
        };
        let Some(mut pending) = self.pending_point_writes.remove(&request.rpc_id) else {
            return abort();
        };
        // Host completion is asynchronous. Re-check the Station fence at the
        // commit boundary: a valid ACK from the old generation must never
        // mutate the projection or audit journal after redeployment/restart.
        if runtime.state() != crate::station_runtime::StationRuntimeState::Running
            || runtime.generation() != pending.request.station_generation
            || runtime.generation() != request.station_generation
            || runtime.station_id() != pending.principal.station_id
            || pending.principal.expected_station_generation != runtime.generation()
            || pending.principal.lease_epoch != pending.request.worker_epoch
            || pending.request.rpc_id != request.rpc_id
            || pending.request.station_generation != request.station_generation
            || pending.request.worker_epoch != request.worker_epoch
            || pending.request.service != request.service
            || pending.request.invoke_id != request.invoke_id
        {
            return abort();
        }
        if !matches!(&response.outcome, BacnetServerRpcOutcome::Ack { .. }) {
            return response;
        }
        let encoded_results = match &response.outcome {
            BacnetServerRpcOutcome::Ack { encoded_value } => encoded_value
                .get("host_results")
                .and_then(Value::as_array)
                .cloned(),
            _ => None,
        };
        let Some(encoded_results) = encoded_results else {
            return abort();
        };
        if encoded_results.is_empty()
            || encoded_results.len() > pending.events.len()
            || pending.item_command_ids.len() != pending.events.len()
            || pending.host_targets.len() != pending.events.len()
            || pending.host_priorities.len() != pending.events.len()
        {
            return abort();
        }

        // dispatch_server_service stages every WPM item into its candidate
        // before the Host runs. Reset the point projection to its pre-request
        // snapshot, then overlay only independently confirmed Host readbacks.
        // This prevents a failed/later WPM element leaking into the Station
        // projection when an earlier element has already succeeded.
        for event in &pending.events {
            let original = pending
                .original_device
                .export_table
                .get(event.object)
                .map_err(|_| ())
                .ok();
            let Some(original) = original else {
                return abort();
            };
            let Ok(candidate) = pending.candidate.export_table.get_mut(event.object) else {
                return abort();
            };
            candidate.present_value = original.present_value.clone();
            candidate.priority_array = original.priority_array.clone();
            candidate.value_revision = original.value_revision;
        }

        let mut successful_count = 0usize;
        let mut failed = None;
        for (index, encoded) in encoded_results.iter().enumerate() {
            let Some(object) = encoded.as_object() else {
                return abort();
            };
            match (object.get("ok"), object.get("error")) {
                (Some(host_result), None) if !host_result.is_null() => {
                    if failed.is_some()
                        || apply_host_bacnet_write_readback(
                            &mut pending.candidate,
                            std::slice::from_mut(&mut pending.events[index]),
                            &pending.item_command_ids[index],
                            pending.host_targets[index],
                            pending.host_priorities[index],
                            host_result,
                        )
                        .is_err()
                    {
                        return abort();
                    }
                    successful_count += 1;
                }
                (None, Some(Value::String(reason))) if !reason.is_empty() => {
                    if failed.is_some() || index + 1 != encoded_results.len() {
                        return abort();
                    }
                    failed = Some((index, reason.clone()));
                }
                _ => return abort(),
            }
        }
        let is_wpm = pending.request.service == BacnetServerRpcService::WritePropertyMultiple;
        if failed.is_some() && !is_wpm {
            return abort();
        }
        if failed.is_none() && successful_count != pending.events.len() {
            return abort();
        }
        if successful_count == 0 && failed.is_none() {
            return abort();
        }

        // Host stops at the first failed item. Commit every confirmed success
        // and its audit as one Station projection transaction, then return the
        // BACnet WPM error for the first uncommitted item. Never ACK the batch.
        pending.events.truncate(successful_count);
        if successful_count > 0 {
            // Partial WPM commits are monotonic prefixes. When a retry makes
            // additional progress, persist only the newly confirmed suffix;
            // otherwise the already-audited prefix would be duplicated under
            // a new partial-N idempotency key.
            let commit_id = if failed.is_some() {
                format!("{}-partial-{successful_count}", pending.command_id)
            } else {
                pending.command_id.clone()
            };
            let mut replayed_device = None;
            let mut committed_prefix = 0usize;
            if is_wpm {
                // Reconstruct the monotonic commit chain before looking up the
                // current transaction. A partial-N audit starts at the first
                // item NOT included in the preceding partial commit, not
                // necessarily at item zero. Looking it up against item zero
                // first turns a legitimate retry into an idempotency collision.
                committed_prefix = match resolve_wpm_committed_prefix(
                    &pending.command_id,
                    successful_count,
                    |prefix_id, event_index| {
                        let event = pending.events.get(event_index)?;
                        match self.durable_point_write_replay_lookup.as_mut() {
                            Some(lookup) => {
                                lookup(prefix_id, &pending.request, &pending.principal, event)
                                    .ok()
                                    .map(|replay| replay.is_some())
                            }
                            None => None,
                        }
                    },
                ) {
                    Some(prefix) => prefix,
                    None => return abort(),
                };

                // The exact current transaction begins immediately after the
                // longest previously committed prefix. Preserve strict
                // collision handling: only an absent key may be committed.
                let Some(event) = pending.events.get(committed_prefix) else {
                    return abort();
                };
                let replay = match self.durable_point_write_replay_lookup.as_mut() {
                    Some(lookup) => lookup(&commit_id, &pending.request, &pending.principal, event),
                    None => return abort(),
                };
                match replay {
                    Ok(Some((device, _record))) => replayed_device = Some(device),
                    Ok(None) => {}
                    Err(_) => return abort(),
                }
            }

            if let Some(device) = replayed_device {
                self.device = device;
            } else {
                let new_events = &pending.events[committed_prefix..];
                if new_events.is_empty() {
                    return abort();
                }
                let Some(commit) = self.durable_point_write_commit.as_mut() else {
                    return abort();
                };
                let committed_device = match commit(
                    &commit_id,
                    &pending.request,
                    &pending.principal,
                    &pending.candidate,
                    new_events,
                ) {
                    Ok(device) => device,
                    Err(_) => return abort(),
                };
                self.device = committed_device;
            }
        }

        if let Some((failed_index, _reason)) = failed {
            let writes = pending
                .request
                .decoded_request
                .get("writes")
                .and_then(Value::as_array);
            let Some(write) = writes.and_then(|items| items.get(failed_index)) else {
                return abort();
            };
            let Ok(object) = serde_json::from_value::<BacnetObjectId>(
                write.get("object").cloned().unwrap_or(Value::Null),
            ) else {
                return abort();
            };
            let property_id = write
                .get("property_id")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            let Some(property_id) = property_id else {
                return abort();
            };
            let array_index = write
                .get("array_index")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            response.outcome = BacnetServerRpcOutcome::WritePropertyMultipleError {
                error_class: 2,
                error_code: 41,
                object_type: object.object_type,
                object_instance: object.instance,
                property_id,
                array_index,
            };
            return response;
        }

        if let BacnetServerRpcOutcome::Ack { encoded_value } = &mut response.outcome {
            if let Some(outcome) = encoded_value
                .get_mut("outcome")
                .and_then(Value::as_object_mut)
            {
                if let Some(first_event) = pending.events.first() {
                    if let Ok(present_value) = serde_json::to_value(&first_event.resulting_value) {
                        outcome.insert("present_value".to_owned(), present_value);
                    }
                    outcome.insert(
                        "value_revision".to_owned(),
                        Value::from(first_event.resulting_revision),
                    );
                    let active_priority = pending
                        .candidate
                        .export_table
                        .get(first_event.object)
                        .ok()
                        .and_then(|object| {
                            object
                                .priority_array
                                .iter()
                                .position(|slot| !matches!(slot, BacnetServerValue::Null))
                        })
                        .map(|index| Value::from((index + 1) as u64))
                        .unwrap_or(Value::Null);
                    outcome.insert("active_priority".to_owned(), active_priority);
                }
            }
            if let Some(encoded_object) = encoded_value.as_object_mut() {
                encoded_object.remove("host_results");
            }
        }
        response
    }

    fn dispatch_with_command_authority(
        &mut self,
        runtime: &mut StationRuntime,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        authority: Option<&CommandAuthorityStore>,
        now_ns: u64,
    ) -> BacnetServerRpcResponse {
        if matches!(
            &request.service,
            BacnetServerRpcService::WriteProperty | BacnetServerRpcService::WritePropertyMultiple
        ) {
            let Some(authority) = authority else {
                return BacnetServerRpcResponse {
                    schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
                    rpc_id: request.rpc_id.clone(),
                    invoke_id: request.invoke_id,
                    service: request.service,
                    station_generation: request.station_generation,
                    worker_epoch: request.worker_epoch,
                    outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
                };
            };
            if self
                .preflight_station_command_authority(runtime, request, binding, authority, now_ns)
                .is_err()
            {
                return BacnetServerRpcResponse {
                    schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
                    rpc_id: request.rpc_id.clone(),
                    invoke_id: request.invoke_id,
                    service: request.service,
                    station_generation: request.station_generation,
                    worker_epoch: request.worker_epoch,
                    outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
                };
            }
        }
        let _gate_reset = if matches!(
            request.service,
            BacnetServerRpcService::WriteProperty | BacnetServerRpcService::WritePropertyMultiple
        ) {
            let Some(gate) = self.command_authority_preflight_gate.as_ref().cloned() else {
                return BacnetServerRpcResponse {
                    schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
                    rpc_id: request.rpc_id.clone(),
                    invoke_id: request.invoke_id,
                    service: request.service,
                    station_generation: request.station_generation,
                    worker_epoch: request.worker_epoch,
                    outcome: BacnetServerRpcOutcome::Abort { reason: 0 },
                };
            };
            gate.store(true, Ordering::Release);
            Some(CommandAuthorityPreflightGateReset(gate))
        } else {
            None
        };
        let previous_now = self.current_monotonic_ms.replace(now_ns / 1_000_000);
        let response = self.dispatch(runtime, request, binding);
        self.current_monotonic_ms = previous_now;
        response
    }
}

fn stable_bacnet_server_lifecycle_transaction_id(
    event: &BacnetObjectLifecycleAuditEvent,
) -> String {
    // Replays of the same Station RPC retain the RPC ID in the audit reason.
    // A new APDU may legitimately reuse an object instance after DeleteObject,
    // so object/generation/epoch alone are not a sufficient idempotency key.
    let fingerprint = Sha256::digest(event.reason.as_bytes());
    let fingerprint_hex = fingerprint[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let operation = match event.operation {
        BacnetObjectLifecycleOperation::Create => "create",
        BacnetObjectLifecycleOperation::Delete => "delete",
    };
    format!(
        "bacnet-{}-{}-{}-{}-{}-{}",
        event.station_generation,
        event.lease_epoch,
        event.object.object_type,
        event.object.instance,
        operation,
        fingerprint_hex,
    )
}

fn stable_bacnet_server_write_command_id(
    request: &BacnetServerRpcRequest,
    principal: &BacnetWritePrincipal,
    now_ns: u64,
) -> Option<String> {
    // BACnet invoke IDs are reusable. Bound the durable dedupe key to the
    // confirmed-service retry window while excluding the C Worker epoch so a
    // Worker restart cannot turn the same in-flight APDU into a new command.
    const DEDUPE_WINDOW_NS: u64 = 30_000_000_000;
    let canonical = serde_json::to_vec(&(
        request.transport,
        request.service,
        request.source.as_str(),
        request.source_port,
        request.invoke_id,
        request.station_generation,
        &request.decoded_request,
        principal.station_id.as_str(),
        principal.principal_id.as_str(),
        now_ns / DEDUPE_WINDOW_NS,
    ))
    .ok()?;
    let digest = Sha256::digest(&canonical);
    let digest_hex = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Some(format!("bwp-{digest_hex}"))
}

fn parse_host_bacnet_server_value(value: &Value) -> Result<BacnetServerValue, String> {
    if value.is_null() {
        return Ok(BacnetServerValue::Null);
    }
    let kind = value
        .get("value_type")
        .and_then(Value::as_str)
        .or_else(|| value.get("kind").and_then(Value::as_str))
        .ok_or_else(|| "host_bacnet_readback_type_missing".to_owned())?;
    let raw = value
        .get("value")
        .ok_or_else(|| "host_bacnet_readback_value_missing".to_owned())?;
    match kind {
        "null" if raw.is_null() => Ok(BacnetServerValue::Null),
        "real" => raw
            .as_f64()
            .filter(|number| number.is_finite())
            .map(BacnetServerValue::Real)
            .ok_or_else(|| "host_bacnet_readback_real_invalid".to_owned()),
        "boolean" => raw
            .as_bool()
            .map(BacnetServerValue::Boolean)
            .ok_or_else(|| "host_bacnet_readback_boolean_invalid".to_owned()),
        "unsigned" | "enumerated" => raw
            .as_u64()
            .and_then(|number| u32::try_from(number).ok())
            .map(BacnetServerValue::Unsigned)
            .ok_or_else(|| "host_bacnet_readback_unsigned_invalid".to_owned()),
        "signed" => raw
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .map(BacnetServerValue::Signed)
            .ok_or_else(|| "host_bacnet_readback_signed_invalid".to_owned()),
        "text" => raw
            .as_str()
            .map(|value| BacnetServerValue::Text(value.to_owned()))
            .ok_or_else(|| "host_bacnet_readback_text_invalid".to_owned()),
        _ => Err("host_bacnet_readback_type_unsupported".to_owned()),
    }
}

fn host_write_payload<'a>(wrapper: &'a Value) -> Result<&'a Value, String> {
    wrapper
        .get("result")
        .filter(|result| result.is_object())
        .ok_or_else(|| "host_bacnet_write_payload_missing".to_owned())
}

fn validate_host_write_payload(
    payload: &Value,
    expected_target: (u64, u64, u64, u64),
    expected_priority: u8,
) -> Result<(), String> {
    if payload.get("acknowledged").and_then(Value::as_bool) != Some(true)
        || payload.get("device_instance").and_then(Value::as_u64) != Some(expected_target.0)
        || payload.get("object_type").and_then(Value::as_u64) != Some(expected_target.1)
        || payload.get("object_instance").and_then(Value::as_u64) != Some(expected_target.2)
        || payload.get("property_id").and_then(Value::as_u64) != Some(expected_target.3)
        || payload.get("priority").and_then(Value::as_u64) != Some(u64::from(expected_priority))
        || payload
            .get("readback_sequence")
            .and_then(Value::as_u64)
            .is_none_or(|sequence| sequence == 0)
        || payload
            .get("readback_observed_at_ns")
            .and_then(Value::as_u64)
            .is_none_or(|observed| observed == 0)
    {
        return Err("host_bacnet_write_readback_evidence_mismatch".to_owned());
    }
    Ok(())
}

fn apply_host_bacnet_write_readback(
    candidate: &mut BacnetServerDevice,
    events: &mut [BacnetWriteAuditEvent],
    command_id: &str,
    host_target: (u64, u64, u64, u64),
    host_priority: u8,
    host_result: &Value,
) -> Result<(), String> {
    let event = events
        .first_mut()
        .ok_or_else(|| "host_bacnet_write_audit_event_missing".to_owned())?;
    let write_payload = host_write_payload(host_result)?;
    if write_payload.get("command_id").and_then(Value::as_str) != Some(command_id) {
        return Err("host_bacnet_write_command_id_mismatch".to_owned());
    }
    validate_host_write_payload(write_payload, host_target, host_priority)?;
    let priority_slot = parse_host_bacnet_server_value(
        write_payload
            .get("priority_slot")
            .ok_or_else(|| "host_bacnet_priority_slot_missing".to_owned())?,
    )?;
    if priority_slot != event.requested_value {
        return Err("host_bacnet_priority_slot_does_not_match_request".to_owned());
    }

    let final_payload = if let Some(previous_priority) = host_result
        .get("relinquished_priority")
        .and_then(Value::as_u64)
    {
        let previous_priority = u8::try_from(previous_priority)
            .ok()
            .filter(|priority| (1..=16).contains(priority))
            .filter(|priority| *priority != host_priority)
            .ok_or_else(|| "host_bacnet_previous_priority_invalid".to_owned())?;
        let relinquish_wrapper = host_result
            .get("relinquish_result")
            .ok_or_else(|| "host_bacnet_relinquish_result_missing".to_owned())?;
        let relinquish_payload = host_write_payload(relinquish_wrapper)?;
        validate_host_write_payload(relinquish_payload, host_target, previous_priority)?;
        let relinquished_slot = parse_host_bacnet_server_value(
            relinquish_payload
                .get("priority_slot")
                .ok_or_else(|| "host_bacnet_relinquish_slot_missing".to_owned())?,
        )?;
        if relinquished_slot != BacnetServerValue::Null {
            return Err("host_bacnet_previous_priority_not_relinquished".to_owned());
        }
        relinquish_payload
    } else {
        write_payload
    };

    let readback = parse_host_bacnet_server_value(
        final_payload
            .get("readback")
            .ok_or_else(|| "host_bacnet_present_value_readback_missing".to_owned())?,
    )?;
    let object = candidate
        .export_table
        .get_mut(event.object)
        .map_err(|error| format!("host_bacnet_export_object_missing:{error:?}"))?;
    if object.point.point_id != event.point_id {
        return Err("host_bacnet_export_point_binding_changed".to_owned());
    }
    // This array belongs to the exported Server object and tracks the APDU's
    // priority (including BACnet's default 16). The Host may separately
    // relinquish a previous physical ProxyExt slot; that must not clear an
    // unrelated inbound Server Priority_Array entry.
    object.priority_array[usize::from(event.priority.0 - 1)] = priority_slot;
    if object.present_value != readback {
        object.value_revision = object
            .value_revision
            .checked_add(1)
            .ok_or_else(|| "bacnet_server_value_revision_exhausted".to_owned())?;
    }
    object.present_value = readback.clone();
    event.resulting_value = readback;
    event.resulting_revision = object.value_revision;
    Ok(())
}

fn bacnet_write_audit_ack_value(
    device: &BacnetServerDevice,
    record: &BacnetServerWriteAuditRecord,
) -> Option<Value> {
    let object = device.export_table.get(record.object).ok()?;
    let active_priority = object
        .priority_array
        .iter()
        .position(|value| !matches!(value, BacnetServerValue::Null))
        .map(|index| (index + 1) as u8);
    Some(serde_json::json!({
        "object": record.object,
        "property_id": record.property_id,
        "outcome": {
            "changed": record.previous_value != record.resulting_value,
            "present_value": record.resulting_value,
            "value_revision": record.resulting_revision,
            "active_priority": active_priority,
        }
    }))
}

fn effective_bacnet_proxy_write_priority(
    requested_priority: Option<u8>,
    proxy_default_priority: u8,
) -> Option<u8> {
    let priority = requested_priority.unwrap_or(proxy_default_priority);
    (1..=16).contains(&priority).then_some(priority)
}

fn host_bacnet_point_write_request(
    runtime: &StationRuntime,
    binding: &TrustedWorkerIngressBinding,
    request: &BacnetServerRpcRequest,
    principal: &BacnetWritePrincipal,
    event: &BacnetWriteAuditEvent,
    command_id: &str,
    now_ns: u64,
) -> Option<HostBacnetPointWriteRequest> {
    let identity = runtime.deployment_identity()?;
    if request.rpc_id.trim().is_empty()
        || request.rpc_id.len() > 60
        || command_id.trim().is_empty()
        || command_id.len() > 60
        || request.deadline_budget_ms == 0
        || request.station_generation != runtime.generation()
        || request.station_generation != identity.generation()
        || request.station_generation != principal.expected_station_generation
        || request.worker_epoch != binding.epoch()
        || principal.lease_epoch != binding.epoch()
        || principal.station_id != runtime.station_id()
        || binding.station_id() != runtime.station_id()
        || identity.station_id() != runtime.station_id()
        || event.station_id != runtime.station_id()
        || event.station_generation != runtime.generation()
        || event.lease_epoch != binding.epoch()
        || event.principal_id != principal.principal_id
        || event.property_id != 85
        || !(1..=16).contains(&event.priority.0)
    {
        return None;
    }
    let decoded_object =
        serde_json::from_value::<BacnetObjectId>(request.decoded_request.get("object")?.clone())
            .ok()?;
    if decoded_object != event.object
        || request.decoded_request.get("property_id")?.as_u64() != Some(85)
        || request
            .decoded_request
            .get("array_index")
            .is_some_and(|value| !value.is_null())
        || request
            .decoded_request
            .get("priority")
            .and_then(Value::as_u64)
            .unwrap_or(16)
            != u64::from(event.priority.0)
    {
        return None;
    }

    // The exported Server object only selects the Station Point. The signed
    // Station ProxyExt is the sole source of the downstream controller target.
    let point = runtime.bacnet_point_command_snapshot(
        &event.point_id,
        now_ns,
        crate::station_runtime::BACNET_POINT_COMMAND_MAX_AGE_NS,
    )?;
    if point.station_id != runtime.station_id()
        || point.point_id != event.point_id
        || point.generation != runtime.generation()
        || !point.proxy.is_valid()
        || point.proxy.array_index.is_some()
        || point.proxy.property_id != event.property_id
        || !point.contract.writable
        || !point.contract.quality_good
        || !point.contract.fresh
        || !point.contract.interlocks_permissive
        || !matches!(point.proxy.object_type, 1 | 2 | 4 | 5 | 14 | 19)
    {
        return None;
    }

    let explicit_priority = request
        .decoded_request
        .get("priority")
        .and_then(Value::as_u64)
        .map(u8::try_from)
        .transpose()
        .ok()?;
    let host_priority =
        effective_bacnet_proxy_write_priority(explicit_priority, point.proxy.write_priority)?;

    let value = match &event.requested_value {
        BacnetServerValue::Null => serde_json::json!({"kind": "null", "value": null}),
        BacnetServerValue::Real(value) if value.is_finite() => {
            serde_json::json!({"kind": "real", "value": value})
        }
        BacnetServerValue::Boolean(value) => {
            serde_json::json!({"kind": "boolean", "value": value})
        }
        BacnetServerValue::Unsigned(value) if matches!(point.proxy.object_type, 14 | 19) => {
            serde_json::json!({"kind": "enumerated", "value": value})
        }
        _ => return None,
    };
    Some(HostBacnetPointWriteRequest {
        request_id: command_id.to_owned(),
        installation_id: identity.installation_id().to_owned(),
        project_id: identity.project_id().to_owned(),
        station_id: identity.station_id().to_owned(),
        // This is the signed Point Owner's DriverInstance, not the ingress
        // Server Worker's driver ID. HostInstanceTable revalidates it.
        driver_instance_id: point.driver_id,
        principal_id: principal.principal_id.clone(),
        point_id: event.point_id.clone(),
        device_instance: u64::from(point.proxy.device_instance),
        object_type: u64::from(point.proxy.object_type),
        object_instance: u64::from(point.proxy.object_instance),
        property_id: u64::from(point.proxy.property_id),
        // The current Host point-write DTO supports Present_Value only.
        array_index: u64::from(u32::MAX),
        // The Server Priority_Array slot and physical ProxyExt command slot
        // are distinct when the APDU omits priority (server default 16).
        priority: u64::from(host_priority),
        value,
        timeout_ms: u64::from(request.deadline_budget_ms).min(30_000),
    })
}

fn bacnet_write_ack_value(
    candidate: &BacnetServerDevice,
    event: &BacnetWriteAuditEvent,
) -> Option<Value> {
    let object = candidate.export_table.get(event.object).ok()?;
    let active_priority = object
        .priority_array
        .iter()
        .position(|value| !matches!(value, BacnetServerValue::Null))
        .map(|index| (index + 1) as u8);
    Some(serde_json::json!({
        "object": event.object,
        "property_id": event.property_id,
        "outcome": {
            "changed": event.previous_value != event.resulting_value,
            "present_value": event.resulting_value,
            "value_revision": event.resulting_revision,
            "active_priority": active_priority,
        }
    }))
}

fn map_object_create_failure(failure: BacnetObjectCreateFailure) -> BacnetServerRpcOutcome {
    match map_object_lifecycle_error(failure.error) {
        BacnetServerRpcOutcome::Error {
            error_class,
            error_code,
        } => BacnetServerRpcOutcome::CreateObjectError {
            error_class,
            error_code,
            first_failed_element_number: failure.first_failed_element_number,
        },
        outcome => outcome,
    }
}

fn map_object_lifecycle_error(error: BacnetObjectLifecycleError) -> BacnetServerRpcOutcome {
    use avic_engineering_core::bacnet_server_contract::BacnetServerError;

    let (error_class, error_code) = match error {
        BacnetObjectLifecycleError::DeleteDisabled
        | BacnetObjectLifecycleError::UnsupportedDeletor
        | BacnetObjectLifecycleError::DeviceObjectNotDeletable => (1, 23),
        BacnetObjectLifecycleError::ObjectSpaceExhausted => (1, 18),
        BacnetObjectLifecycleError::CalendarDuplicateObjectId
        | BacnetObjectLifecycleError::ScheduleDuplicateObjectId => (1, 24),
        BacnetObjectLifecycleError::CalendarDuplicateObjectName
        | BacnetObjectLifecycleError::ScheduleDuplicateObjectName => (1, 0),
        BacnetObjectLifecycleError::UnknownInitialValueProperty => (2, 32),
        BacnetObjectLifecycleError::InitialValueNotSupported => (2, 40),
        BacnetObjectLifecycleError::CalendarInvalidDescriptor
        | BacnetObjectLifecycleError::ScheduleInvalidDescriptor
        | BacnetObjectLifecycleError::NotificationClassInvalidDescriptor
        | BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor
        | BacnetObjectLifecycleError::TrendLogInvalidDescriptor => (2, 9),
        BacnetObjectLifecycleError::NotificationClassDuplicateObjectId
        | BacnetObjectLifecycleError::EventEnrollmentDuplicateObjectId
        | BacnetObjectLifecycleError::TrendLogDuplicateObjectId => (1, 24),
        BacnetObjectLifecycleError::NotificationClassDuplicateObjectName
        | BacnetObjectLifecycleError::EventEnrollmentDuplicateObjectName
        | BacnetObjectLifecycleError::TrendLogDuplicateObjectName => (1, 0),
        BacnetObjectLifecycleError::Model(
            BacnetServerError::UnknownObject
            | BacnetServerError::UnknownCalendar
            | BacnetServerError::UnknownScheduleExport
            | BacnetServerError::UnknownHistoryExport
            | BacnetServerError::UnknownEventEnrollment
            | BacnetServerError::UnknownNotificationClass,
        ) => (1, 31),
        BacnetObjectLifecycleError::Model(
            BacnetServerError::NotificationClassInUse | BacnetServerError::FolderNotEmpty,
        ) => (1, 83),
        BacnetObjectLifecycleError::Model(BacnetServerError::ObjectInstanceOutOfRange) => (1, 37),
        BacnetObjectLifecycleError::UnknownObjectType => (1, 36),
        BacnetObjectLifecycleError::CreateDisabled
        | BacnetObjectLifecycleError::UnsupportedCreator => (1, 4),
        BacnetObjectLifecycleError::Model(_) => (1, 0),
    };
    BacnetServerRpcOutcome::Error {
        error_class,
        error_code,
    }
}

fn backup_file_object(request: &BacnetServerRpcRequest) -> Option<BacnetObjectId> {
    if !matches!(
        request.service,
        BacnetServerRpcService::AtomicReadFile | BacnetServerRpcService::AtomicWriteFile
    ) {
        return None;
    }
    let object = request.decoded_request.get("object")?.clone();
    serde_json::from_value::<BacnetObjectId>(object).ok()
}

fn device_audit_event(
    request: &BacnetServerRpcRequest,
    principal: &BacnetWritePrincipal,
    operation: &str,
    outcome: &str,
    reason: String,
) -> BacnetDeviceAuditEvent {
    BacnetDeviceAuditEvent {
        generation: request.station_generation,
        principal_id: principal.principal_id.clone(),
        peer_id: request.peer_id(),
        operation: operation.to_owned(),
        outcome: outcome.to_owned(),
        reason,
    }
}

fn note_backup_file_communication(
    handler: &mut DeviceHandlerRuntime,
    request: &BacnetServerRpcRequest,
    principal: &BacnetWritePrincipal,
) -> Result<(), String> {
    let Some(object) = backup_file_object(request) else {
        return Ok(());
    };
    if handler.state.backup_file_id.as_ref() != Some(&object)
        || matches!(
            &handler.state.backup_restore,
            &BacnetBackupRestorePhase::Idle
        )
    {
        return Ok(());
    }
    let now = (handler.clock)()?;
    let previous = handler.state.clone();
    if !handler.state.note_backup_file_communication(object, now) {
        return Ok(());
    }
    let event = device_audit_event(
        request,
        principal,
        "backup_file_communication",
        "accepted",
        "Configured backup File object accessed during an active backup/restore session".to_owned(),
    );
    if let Err(error) = (handler.commit)(&handler.state, &event, None) {
        handler.state = previous;
        return Err(error);
    }
    Ok(())
}

fn device_handler_error_outcome(error: &BacnetDeviceHandlerError) -> BacnetServerRpcOutcome {
    match error {
        BacnetDeviceHandlerError::Unauthorized(_) => BacnetServerRpcOutcome::Error {
            error_class: 2,
            error_code: 40,
        },
        BacnetDeviceHandlerError::InvalidDuration => BacnetServerRpcOutcome::Reject { reason: 6 },
        BacnetDeviceHandlerError::CommunicationDisabled => BacnetServerRpcOutcome::Error {
            error_class: 5,
            error_code: 83,
        },
        BacnetDeviceHandlerError::InvalidTransition => BacnetServerRpcOutcome::Error {
            error_class: 5,
            error_code: 0,
        },
        BacnetDeviceHandlerError::StaleGeneration
        | BacnetDeviceHandlerError::InvalidIdentity
        | BacnetDeviceHandlerError::AuditFailed(_) => BacnetServerRpcOutcome::Abort { reason: 0 },
    }
}

fn dispatch_device_handler(
    handler: &mut DeviceHandlerRuntime,
    runtime: &mut StationRuntime,
    request: &BacnetServerRpcRequest,
    principal: &BacnetWritePrincipal,
) -> BacnetServerRpcResponse {
    let response = |outcome| BacnetServerRpcResponse {
        schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
        rpc_id: request.rpc_id.clone(),
        invoke_id: request.invoke_id,
        service: request.service,
        station_generation: request.station_generation,
        worker_epoch: request.worker_epoch,
        outcome,
    };
    if handler.state.generation != runtime.generation() {
        return response(BacnetServerRpcOutcome::Abort { reason: 0 });
    }
    let peer_id = request.peer_id();
    let now = match (handler.clock)() {
        Ok(value) => value,
        Err(_) => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
    };
    let previous = handler.state.clone();
    let mut audit_event = None;
    let transition: Result<(), BacnetDeviceHandlerError>;
    let operation_name;
    let intent: Option<BacnetDeviceIntent>;
    match request.service {
        BacnetServerRpcService::DeviceCommunicationControl => {
            let decoded = match serde_json::from_value::<DeviceCommunicationControlApduRequest>(
                request.decoded_request.clone(),
            ) {
                Ok(value) => value,
                Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
            };
            let DeviceCommunicationControlApduRequest {
                mode,
                duration_minutes,
                mut password,
            } = decoded;
            operation_name = match mode {
                BacnetDeviceCommunicationMode::Enable => "device_communication_enable",
                BacnetDeviceCommunicationMode::Disable => "device_communication_disable",
                BacnetDeviceCommunicationMode::DisableInitiation => {
                    "device_communication_disable_initiation"
                }
            };
            let password_result = (handler.verify_password)(principal, password.as_deref());
            if let Some(secret) = password.as_mut() {
                secret.zeroize();
            }
            if let Err(reason) = password_result {
                let event =
                    device_audit_event(request, principal, operation_name, "denied", reason);
                if (handler.commit)(&handler.state, &event, None).is_err() {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 4,
                    error_code: 26,
                });
            }
            transition = handler.state.apply_communication_control(
                BacnetDeviceRequestContext {
                    generation: runtime.generation(),
                    principal_id: &principal.principal_id,
                    peer_id: &peer_id,
                },
                BacnetDeviceCommunicationControlRequest {
                    mode,
                    duration_minutes,
                },
                now,
                |authorization| (handler.authorize)(principal, authorization),
                |event| {
                    audit_event = Some(event.clone());
                    Ok(())
                },
            );
            intent = None;
        }
        BacnetServerRpcService::ReinitializeDevice => {
            let decoded = match serde_json::from_value::<ReinitializeDeviceApduRequest>(
                request.decoded_request.clone(),
            ) {
                Ok(value) => value,
                Err(_) => return response(BacnetServerRpcOutcome::Reject { reason: 4 }),
            };
            let ReinitializeDeviceApduRequest {
                operation,
                mut password,
            } = decoded;
            operation_name = match operation {
                BacnetReinitializeOperation::ColdStart => "device_cold_restart",
                BacnetReinitializeOperation::WarmStart => "device_warm_restart",
                BacnetReinitializeOperation::StartBackup => "device_backup_start",
                BacnetReinitializeOperation::EndBackup => "device_backup_end",
                BacnetReinitializeOperation::StartRestore => "device_restore_start",
                BacnetReinitializeOperation::EndRestore => "device_restore_end",
                BacnetReinitializeOperation::AbortRestore => "device_restore_abort",
            };
            // Niagara checks the BACnet export license before password validation.
            let export_authorization = BacnetDeviceAuthorization {
                generation: runtime.generation(),
                principal_id: principal.principal_id.clone(),
                peer_id: peer_id.clone(),
                operation: operation_name.to_owned(),
                requires_indefinite_grant: false,
                requires_export_license: true,
                requires_reinitialize_allowed: false,
                requires_communication_enabled: false,
                requires_operational_device: false,
            };
            if let Err(reason) = (handler.authorize)(principal, &export_authorization) {
                let event =
                    device_audit_event(request, principal, operation_name, "denied", reason);
                if (handler.commit)(&handler.state, &event, None).is_err() {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 5,
                    error_code: 45,
                });
            }
            let password_result = (handler.verify_password)(principal, password.as_deref());
            if let Some(secret) = password.as_mut() {
                secret.zeroize();
            }
            if let Err(reason) = password_result {
                let event =
                    device_audit_event(request, principal, operation_name, "denied", reason);
                if (handler.commit)(&handler.state, &event, None).is_err() {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 4,
                    error_code: 26,
                });
            }
            // Niagara checks ReinitializeAllowed only after password validation.
            let reinitialize_authorization = BacnetDeviceAuthorization {
                generation: runtime.generation(),
                principal_id: principal.principal_id.clone(),
                peer_id: peer_id.clone(),
                operation: operation_name.to_owned(),
                requires_indefinite_grant: false,
                requires_export_license: false,
                requires_reinitialize_allowed: true,
                requires_communication_enabled: false,
                requires_operational_device: false,
            };
            if let Err(reason) = (handler.authorize)(principal, &reinitialize_authorization) {
                let event =
                    device_audit_event(request, principal, operation_name, "denied", reason);
                if (handler.commit)(&handler.state, &event, None).is_err() {
                    return response(BacnetServerRpcOutcome::Abort { reason: 0 });
                }
                return response(BacnetServerRpcOutcome::Error {
                    error_class: 5,
                    error_code: 29,
                });
            }
            let reinitialize = handler.state.reinitialize_with_warm_restart_support(
                BacnetDeviceRequestContext {
                    generation: runtime.generation(),
                    principal_id: &principal.principal_id,
                    peer_id: &peer_id,
                },
                operation,
                handler.warm_restart_supported,
                |authorization| {
                    let mut remaining = authorization.clone();
                    remaining.requires_export_license = false;
                    remaining.requires_reinitialize_allowed = false;
                    (handler.authorize)(principal, &remaining)
                },
                |event| {
                    audit_event = Some(event.clone());
                    Ok(())
                },
            );
            intent = match reinitialize.as_ref() {
                Ok(BacnetDeviceIntent::None) | Err(_) => None,
                Ok(intent) => Some(intent.clone()),
            };
            transition = reinitialize.map(|_| ());
        }
        _ => return response(BacnetServerRpcOutcome::Abort { reason: 0 }),
    }
    let event = audit_event.unwrap_or_else(|| {
        let reason = transition
            .as_ref()
            .err()
            .map(|error| format!("{error:?}"))
            .unwrap_or_else(|| "BACnet DeviceHandler transition".to_owned());
        device_audit_event(request, principal, operation_name, "denied", reason)
    });
    if (handler.commit)(&handler.state, &event, intent).is_err() {
        handler.state = previous;
        return response(BacnetServerRpcOutcome::Abort { reason: 0 });
    }
    runtime.set_bacnet_device_communication_state(handler.state.communication.clone());
    match transition {
        Ok(_) => response(BacnetServerRpcOutcome::Ack {
            encoded_value: serde_json::json!({}),
        }),
        Err(error) => response(device_handler_error_outcome(&error)),
    }
}

fn live_trend_log_property_value(
    property_id: u32,
    status: &avic_engineering_core::bacnet_server_history::BacnetHistoryBufferStatus,
) -> Option<BacnetReadPropertyValue> {
    match property_id {
        PROP_BUFFER_SIZE => Some(BacnetReadPropertyValue::Unsigned(status.buffer_size)),
        PROP_RECORD_COUNT => Some(BacnetReadPropertyValue::Unsigned(status.record_count)),
        PROP_TOTAL_RECORD_COUNT => u32::try_from(status.total_record_count)
            .ok()
            .map(BacnetReadPropertyValue::Unsigned),
        _ => None,
    }
}

fn encode_rust_schedule_calendar_property(
    device: &BacnetServerDevice,
    object: BacnetObjectId,
    property_id: u32,
    array_index: Option<u32>,
) -> Result<Option<Vec<u8>>, ()> {
    use avic_engineering_core::bacnet_schedule_wire_encode as wire;
    if object.object_type == 6 && property_id == 23 {
        let key = format!("6:{}", object.instance);
        let Some(calendar) = device.calendars.descriptors.get(&key) else {
            return Ok(None);
        };
        let bytes = match array_index {
            None => wire::encode_calendar_date_list(&calendar.date_list),
            Some(0) => return Ok(None),
            Some(index) => wire::encode_calendar_date_list_entry(&calendar.date_list, index),
        }
        .map_err(|_| ())?;
        return Ok(Some(bytes));
    }
    if object.object_type != 17 {
        return Ok(None);
    }
    let Some(schedule) = device.schedule_exports.descriptors.get(&object.instance) else {
        return Ok(None);
    };
    if let Some(program) = schedule.wire_program.as_ref() {
        if property_id == 38 {
            let calendar_exists = |instance: u32| {
                device.calendars.descriptors.values().any(|calendar| {
                    calendar.id.object_type == 6 && calendar.id.instance == instance
                })
            };
            if program.calendar_reference.is_some_and(|instance| !calendar_exists(instance))
                || program.exception_schedule.iter().flat_map(|event| &event.dates).any(|date| {
                    matches!(
                        date,
                        avic_engineering_core::bacnet_server_schedule::ScheduleExceptionDate::CalendarReference { instance }
                            if !calendar_exists(*instance)
                    )
                })
            {
                return Err(());
            }
        }
        let bytes = match (property_id, array_index) {
            (32, None) => wire::encode_effective_period(program),
            (38, None) => wire::encode_exception_schedule(program),
            (38, Some(0)) | (54, Some(0)) | (123, Some(0)) => return Ok(None),
            (38, Some(index)) => wire::encode_exception_schedule_entry(program, index),
            (54, None) => {
                wire::encode_object_property_references(&program.list_of_object_property_references)
            }
            (54, Some(index)) => wire::encode_object_property_reference_entry(
                &program.list_of_object_property_references,
                index,
            ),
            (85 | 88 | 174, None) => wire::encode_schedule_scalar_property(program, property_id),
            (123, None) => wire::encode_weekly_schedule(program),
            (123, Some(index)) => wire::encode_weekly_schedule_day(program, index),
            _ => return Ok(None),
        }
        .map_err(|_| ())?;
        return Ok(Some(bytes));
    }
    let Some(program) = schedule.program.as_ref() else {
        return Ok(None);
    };
    if property_id == 38 {
        let calendar_exists =
            |instance: u32| {
                device.calendars.descriptors.values().any(|calendar| {
                    calendar.id.object_type == 6 && calendar.id.instance == instance
                })
            };
        if program.calendar_reference.is_some_and(|instance| !calendar_exists(instance))
            || program.exception_schedule.iter().flat_map(|event| &event.dates).any(|date| {
                matches!(
                    date,
                    avic_engineering_core::bacnet_server_schedule::ScheduleExceptionDate::CalendarReference { instance }
                        if !calendar_exists(*instance)
                )
            })
        {
            return Err(());
        }
    }
    wire::encode_legacy_schedule_property(program, property_id, array_index).map_err(|_| ())
}

fn encoded_property_value(bytes: Vec<u8>) -> Value {
    let hex = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    serde_json::json!({
        "kind": "bacnet_encoded_property",
        "value": hex,
    })
}

fn serialize_bacnet_server_ack(
    ack: &BacnetServerServiceAck,
    device: &BacnetServerDevice,
) -> Result<Value, ()> {
    let mut encoded = serde_json::to_value(ack).map_err(|_| ())?;
    match ack {
        BacnetServerServiceAck::ReadProperty(read_ack) => {
            if let Some(bytes) = encode_rust_schedule_calendar_property(
                device,
                read_ack.object,
                read_ack.property_id,
                read_ack.array_index,
            )? {
                let value = encoded
                    .get_mut("value")
                    .and_then(Value::as_object_mut)
                    .and_then(|ack| ack.get_mut("value"))
                    .ok_or(())?;
                *value = encoded_property_value(bytes);
            }
        }
        BacnetServerServiceAck::ReadPropertyMultiple(read_ack) => {
            let results = encoded
                .get_mut("value")
                .and_then(Value::as_object_mut)
                .and_then(|ack| ack.get_mut("results"))
                .and_then(Value::as_array_mut)
                .ok_or(())?;
            if results.len() != read_ack.results.len() {
                return Err(());
            }
            for (index, result) in read_ack.results.iter().enumerate() {
                let avic_engineering_core::bacnet_server_read::BacnetReadPropertyResult::Value {
                    ack,
                } = result
                else {
                    continue;
                };
                if let Some(bytes) = encode_rust_schedule_calendar_property(
                    device,
                    ack.object,
                    ack.property_id,
                    ack.array_index,
                )? {
                    let value = results[index]
                        .get_mut("ack")
                        .and_then(Value::as_object_mut)
                        .and_then(|ack| ack.get_mut("value"))
                        .ok_or(())?;
                    *value = encoded_property_value(bytes);
                }
            }
        }
        _ => {}
    }
    Ok(encoded)
}

fn update_live_trend_log_rpm_values(ack: &mut BacnetServerServiceAck, runtime: &StationRuntime) {
    let BacnetServerServiceAck::ReadPropertyMultiple(ack) = ack else {
        return;
    };
    for result in &mut ack.results {
        let (object, property_id, array_index) = match result {
            BacnetReadPropertyResult::Value { ack } => {
                (ack.object, ack.property_id, ack.array_index)
            }
            BacnetReadPropertyResult::Error {
                object,
                property_id,
                array_index,
                ..
            } => (*object, *property_id, *array_index),
        };
        if object.object_type != 20 || array_index.is_some() {
            continue;
        }
        let Ok(status) = runtime.bacnet_history_status(object.object_type, object.instance) else {
            continue;
        };
        let Some(value) = live_trend_log_property_value(property_id, &status) else {
            continue;
        };
        *result = BacnetReadPropertyResult::Value {
            ack: BacnetReadPropertyAck {
                object,
                property_id,
                array_index,
                value,
            },
        };
    }
}

fn map_file_descriptor_write_error(
    error: avic_engineering_core::bacnet_server_write::BacnetServerWriteError,
) -> BacnetServerRpcOutcome {
    use avic_engineering_core::bacnet_server_write::BacnetServerWriteError as WriteError;
    match error {
        WriteError::UnknownFileObject => BacnetServerRpcOutcome::Error {
            error_class: 1,
            error_code: 1000,
        },
        WriteError::ArrayIndexNotSupported => BacnetServerRpcOutcome::Error {
            error_class: 2,
            error_code: 50,
        },
        WriteError::FileReadOnly | WriteError::FilePropertyNotWritable => {
            BacnetServerRpcOutcome::Error {
                error_class: 2,
                error_code: 40,
            }
        }
        WriteError::InvalidFileValue => BacnetServerRpcOutcome::Error {
            error_class: 2,
            error_code: 37,
        },
        WriteError::UnknownFileProperty => BacnetServerRpcOutcome::Error {
            error_class: 2,
            error_code: 32,
        },
        WriteError::FileStoreIo => BacnetServerRpcOutcome::Error {
            error_class: 0,
            error_code: 25,
        },
        WriteError::AuthorizationDenied(_) => BacnetServerRpcOutcome::Error {
            error_class: 2,
            error_code: 40,
        },
        WriteError::FileTransfer(_)
        | WriteError::InvalidStationFence
        | WriteError::InvalidPrincipal
        | WriteError::AuditUnavailable(_)
        | WriteError::Server(_)
        | WriteError::TooManyProperties
        | WriteError::UnsupportedProperty
        | WriteError::WriteMultipleItemFailed { .. } => BacnetServerRpcOutcome::Abort { reason: 0 },
    }
}

fn map_file_write_error(error: BacnetFileTransferError) -> BacnetServerRpcOutcome {
    match error {
        BacnetFileTransferError::UnknownFile => BacnetServerRpcOutcome::Error {
            error_class: 1,
            error_code: 31,
        },
        BacnetFileTransferError::AccessMethodMismatch => BacnetServerRpcOutcome::Error {
            error_class: 5,
            error_code: 10,
        },
        BacnetFileTransferError::NegativeOffsetUnsupported
        | BacnetFileTransferError::InvalidRange => BacnetServerRpcOutcome::Error {
            error_class: 5,
            error_code: 11,
        },
        // Niagara FileHandler forwards the descriptor's device/file I/O error.
        BacnetFileTransferError::ReadOnly => BacnetServerRpcOutcome::Error {
            error_class: 5,
            error_code: 5,
        },
        BacnetFileTransferError::TransferTooLarge => BacnetServerRpcOutcome::Reject { reason: 6 },
        BacnetFileTransferError::InvalidDescriptor
        | BacnetFileTransferError::StaleBinding
        | BacnetFileTransferError::StaleContentRevision
        | BacnetFileTransferError::InvalidSnapshot
        | BacnetFileTransferError::RevisionExhausted => BacnetServerRpcOutcome::Abort { reason: 0 },
    }
}

/// File snapshots are Station-generation scoped. A descriptor retained by an
/// old dispatcher must never expose bytes after the Station has been redeployed.
fn bacnet_file_snapshot_matches_station(
    snapshot: &BacnetFileContentSnapshot,
    station_id: &str,
    generation: u64,
) -> bool {
    !station_id.trim().is_empty()
        && generation > 0
        && snapshot.binding.station_id == station_id
        && snapshot.binding.generation == generation
}

fn map_file_read_error(error: BacnetFileTransferError) -> BacnetServerRpcOutcome {
    match error {
        BacnetFileTransferError::UnknownFile => BacnetServerRpcOutcome::Error {
            error_class: 1,
            error_code: 31,
        },
        BacnetFileTransferError::AccessMethodMismatch => BacnetServerRpcOutcome::Error {
            error_class: 5,
            error_code: 10,
        },
        BacnetFileTransferError::NegativeOffsetUnsupported
        | BacnetFileTransferError::InvalidRange => BacnetServerRpcOutcome::Error {
            error_class: 5,
            error_code: 11,
        },
        BacnetFileTransferError::TransferTooLarge => BacnetServerRpcOutcome::Reject { reason: 6 },
        BacnetFileTransferError::InvalidDescriptor
        | BacnetFileTransferError::StaleBinding
        | BacnetFileTransferError::StaleContentRevision
        | BacnetFileTransferError::ReadOnly
        | BacnetFileTransferError::InvalidSnapshot
        | BacnetFileTransferError::RevisionExhausted => BacnetServerRpcOutcome::Abort { reason: 0 },
    }
}

fn map_service_error(error: BacnetServerServiceError) -> BacnetServerRpcOutcome {
    use avic_engineering_core::bacnet_server_write::BacnetServerWriteError as WriteError;
    if let BacnetServerServiceError::WriteProperty(WriteError::WriteMultipleItemFailed {
        object,
        property_id,
        array_index,
        error: inner,
        ..
    }) = &error
    {
        let mapped = map_service_error(BacnetServerServiceError::WriteProperty(*inner.clone()));
        if let BacnetServerRpcOutcome::Error {
            error_class,
            error_code,
        } = mapped
        {
            return BacnetServerRpcOutcome::WritePropertyMultipleError {
                error_class,
                error_code,
                object_type: object.object_type,
                object_instance: object.instance,
                property_id: *property_id,
                array_index: *array_index,
            };
        }
        return BacnetServerRpcOutcome::Abort { reason: 0 };
    }

    use avic_engineering_core::bacnet_server_read::BacnetReadPropertyError as ReadError;

    let pair = match error {
        BacnetServerServiceError::ReadProperty(ReadError::InvalidDeviceObject)
        | BacnetServerServiceError::ReadProperty(ReadError::UnknownObject) => Some((1, 31)),
        BacnetServerServiceError::ReadProperty(ReadError::UnknownProperty) => Some((2, 32)),
        BacnetServerServiceError::ReadProperty(ReadError::PropertyNotSupported) => Some((2, 27)),
        BacnetServerServiceError::ReadProperty(ReadError::InvalidArrayIndex) => Some((2, 42)),
        BacnetServerServiceError::ReadProperty(ReadError::NonFiniteValue)
        | BacnetServerServiceError::ReadProperty(ReadError::ValueOutOfRange) => Some((2, 37)),
        BacnetServerServiceError::WriteProperty(WriteError::UnsupportedProperty) => Some((2, 40)),
        BacnetServerServiceError::WriteProperty(WriteError::ArrayIndexNotSupported) => {
            Some((2, 50))
        }
        BacnetServerServiceError::WriteProperty(WriteError::AuthorizationDenied(_)) => {
            Some((2, 40))
        }
        BacnetServerServiceError::WriteProperty(WriteError::Server(
            avic_engineering_core::bacnet_server_contract::BacnetServerError::UnknownObject,
        )) => Some((1, 31)),
        BacnetServerServiceError::WriteProperty(WriteError::Server(
            avic_engineering_core::bacnet_server_contract::BacnetServerError::PropertyNotWritable,
        )) => Some((2, 40)),
        BacnetServerServiceError::WriteProperty(WriteError::Server(
            avic_engineering_core::bacnet_server_contract::BacnetServerError::InvalidPriority
            | avic_engineering_core::bacnet_server_contract::BacnetServerError::ValueTypeMismatch
            | avic_engineering_core::bacnet_server_contract::BacnetServerError::NonFiniteReal,
        )) => Some((2, 37)),
        _ => None,
    };
    match pair {
        Some((error_class, error_code)) => BacnetServerRpcOutcome::Error {
            error_class,
            error_code,
        },
        None => BacnetServerRpcOutcome::Abort { reason: 0 },
    }
}

#[test]
fn stable_bacnet_write_command_id_survives_worker_epoch_change_only_within_retry_window() {
    let request = BacnetServerRpcRequest {
        schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
        rpc_id: "rpc-first".to_owned(),
        invoke_id: 7,
        transport: crate::bacnet_server_rpc::BacnetServerRpcTransport::BacnetIp,
        source: "192.0.2.44".to_owned(),
        source_port: 47808,
        station_generation: 9,
        worker_epoch: 3,
        deadline_budget_ms: 4_500,
        service: BacnetServerRpcService::WriteProperty,
        decoded_request: serde_json::json!({
            "object": {"object_type": 2, "instance": 17},
            "property_id": 85,
            "priority": 8,
            "value": {"kind": "real", "value": 21.5}
        }),
    };
    let principal = BacnetWritePrincipal {
        principal_id: "engineer".to_owned(),
        station_id: "station-1".to_owned(),
        expected_station_generation: 9,
        lease_epoch: 3,
    };
    let first = stable_bacnet_server_write_command_id(&request, &principal, 1_000_000_000)
        .expect("stable command ID");

    let mut restarted_worker_retry = request.clone();
    restarted_worker_retry.rpc_id = "rpc-after-restart".to_owned();
    restarted_worker_retry.worker_epoch = 4;
    restarted_worker_retry.deadline_budget_ms = 3_500;
    let retry =
        stable_bacnet_server_write_command_id(&restarted_worker_retry, &principal, 2_000_000_000)
            .expect("stable retry ID");
    assert_eq!(first, retry);

    let after_retry_window =
        stable_bacnet_server_write_command_id(&request, &principal, 31_000_000_000)
            .expect("new transaction ID");
    assert_ne!(first, after_retry_window);

    let mut different_value = request;
    different_value.decoded_request["value"]["value"] = serde_json::json!(22.0);
    let different =
        stable_bacnet_server_write_command_id(&different_value, &principal, 2_000_000_000)
            .expect("different command ID");
    assert_ne!(first, different);
}

#[cfg(test)]
mod wpm_replay_prefix_tests {
    use super::*;

    #[test]
    fn wpm_replay_prefix_follows_partial_progression_and_uses_suffix_index() {
        let mut lookups = Vec::new();
        let prefix = resolve_wpm_committed_prefix("cmd", 6, |key, event_index| {
            lookups.push((key.to_owned(), event_index));
            Some(matches!(key, "cmd-partial-2" | "cmd-partial-5"))
        })
        .unwrap();

        assert_eq!(prefix, 5);
        assert_eq!(
            lookups,
            vec![
                ("cmd-partial-1".to_owned(), 0),
                ("cmd-partial-2".to_owned(), 0),
                ("cmd-partial-3".to_owned(), 2),
                ("cmd-partial-4".to_owned(), 2),
                ("cmd-partial-5".to_owned(), 2),
            ]
        );
    }

    #[test]
    fn wpm_replay_prefix_returns_zero_when_no_prior_partial_exists() {
        let prefix =
            resolve_wpm_committed_prefix("cmd", 4, |_key, _event_index| Some(false)).unwrap();
        assert_eq!(prefix, 0);
    }

    #[test]
    fn wpm_replay_prefix_fails_closed_when_lookup_fails() {
        let result = resolve_wpm_committed_prefix("cmd", 4, |key, _event_index| {
            if key == "cmd-partial-2" {
                None
            } else {
                Some(false)
            }
        });
        assert_eq!(result, None);
    }

    #[test]
    fn wpm_replay_prefix_does_not_probe_past_successful_count() {
        let mut calls = 0;
        let prefix = resolve_wpm_committed_prefix("cmd", 1, |_key, _event_index| {
            calls += 1;
            Some(true)
        })
        .unwrap();
        assert_eq!(prefix, 0);
        assert_eq!(calls, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use avic_engineering_core::bacnet_server_events::BacnetEventParameters;
    use avic_engineering_core::bacnet_server_write::BacnetServerWriteError;

    #[test]
    fn event_enrollment_change_of_life_safety_preserves_state_lists_and_mode_reference() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventDeviceObjectPropertyReference, BacnetEventParameters, BacnetEventType,
        };

        let object_identifier: u32 = 7;
        let device_identifier = (8u32 << 22) | 1001;
        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(8),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![6],
                },
                Value::OpeningTag(1),
                Value::Enumerated(2),
                Value::Enumerated(5),
                Value::ClosingTag(1),
                Value::OpeningTag(2),
                Value::Enumerated(0),
                Value::Enumerated(7),
                Value::ClosingTag(2),
                Value::OpeningTag(3),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: object_identifier.to_be_bytes().to_vec(),
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![81],
                },
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: vec![1],
                },
                Value::ContextPrimitive {
                    tag_number: 3,
                    bytes: device_identifier.to_be_bytes().to_vec(),
                },
                Value::ClosingTag(3),
                Value::ClosingTag(8),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(
                &initial,
                BacnetEventType::ChangeOfLifeSafety,
                19,
            ),
            Ok(BacnetEventParameters::ChangeOfLifeSafety {
                time_delay_seconds: 6,
                list_of_life_safety_alarm_values: vec![2, 5],
                list_of_alarm_values: vec![0, 7],
                mode_property_reference: BacnetEventDeviceObjectPropertyReference {
                    object: BacnetObjectId {
                        object_type: 0,
                        instance: 7
                    },
                    property_identifier: 81,
                    array_index: Some(1),
                    device_instance: Some(1001),
                },
            })
        );
    }

    #[test]
    fn event_enrollment_unsigned_range_preserves_unsigned_bounds() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(11),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![4],
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![1, 0],
                },
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: vec![2, 0],
                },
                Value::ClosingTag(11),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::UnsignedRange, 18,),
            Ok(BacnetEventParameters::UnsignedRange {
                time_delay_seconds: 4,
                low_limit: 256,
                high_limit: 512,
            })
        );
    }

    #[test]
    fn event_enrollment_buffer_ready_decodes_niagara_counters() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(10),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![32],
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![7],
                },
                Value::ClosingTag(10),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::BufferReady, 17,),
            Ok(BacnetEventParameters::BufferReady {
                notification_threshold: 32,
                previous_notification_count: 7,
            })
        );
    }

    #[test]
    fn event_enrollment_command_failure_decodes_feedback_reference_losslessly() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventDeviceObjectPropertyReference, BacnetEventParameters, BacnetEventType,
        };

        let object_identifier: u32 = 7;
        let device_identifier = (8u32 << 22) | 1001;
        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(3),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![5],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: object_identifier.to_be_bytes().to_vec(),
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![85],
                },
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: vec![3],
                },
                Value::ContextPrimitive {
                    tag_number: 3,
                    bytes: device_identifier.to_be_bytes().to_vec(),
                },
                Value::ClosingTag(1),
                Value::ClosingTag(3),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::CommandFailure, 16,),
            Ok(BacnetEventParameters::CommandFailure {
                time_delay_seconds: 5,
                feedback_property_reference: BacnetEventDeviceObjectPropertyReference {
                    object: BacnetObjectId {
                        object_type: 0,
                        instance: 7
                    },
                    property_identifier: 85,
                    array_index: Some(3),
                    device_instance: Some(1001),
                },
            })
        );
    }

    #[test]
    fn event_enrollment_change_of_character_string_preserves_encodings_and_alarm_values() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventCharacterStringValue, BacnetEventParameters, BacnetEventType,
        };

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(17),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![9],
                },
                Value::OpeningTag(1),
                Value::CharacterString {
                    encoding: 0,
                    bytes: b"ALARM".to_vec(),
                },
                Value::CharacterString {
                    encoding: 5,
                    bytes: vec![0xc2, 0xb0],
                },
                Value::ClosingTag(1),
                Value::ClosingTag(17),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(
                &initial,
                BacnetEventType::ChangeOfCharacterString,
                14,
            ),
            Ok(BacnetEventParameters::ChangeOfCharacterString {
                time_delay_seconds: 9,
                alarm_values: vec![
                    BacnetEventCharacterStringValue {
                        encoding: 0,
                        bytes: b"ALARM".to_vec(),
                    },
                    BacnetEventCharacterStringValue {
                        encoding: 5,
                        bytes: vec![0xc2, 0xb0],
                    },
                ],
            })
        );
    }

    #[test]
    fn event_enrollment_change_of_status_flags_preserves_selected_flags() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventBitStringValue, BacnetEventParameters, BacnetEventType,
        };

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(18),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![7],
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![4, 0xa0],
                },
                Value::ClosingTag(18),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(
                &initial,
                BacnetEventType::ChangeOfStatusFlags,
                15,
            ),
            Ok(BacnetEventParameters::ChangeOfStatusFlags {
                time_delay_seconds: 7,
                selected_flags: BacnetEventBitStringValue {
                    unused_bits: 4,
                    bytes: vec![0xa0],
                },
            })
        );
    }

    #[test]
    fn event_enrollment_change_of_bitstring_accepts_empty_niagara_sequences() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(0),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![0],
                },
                Value::BitString {
                    unused_bits: 0,
                    bytes: vec![],
                },
                Value::OpeningTag(2),
                Value::ClosingTag(2),
                Value::ClosingTag(0),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(
                &initial,
                BacnetEventType::ChangeOfBitstring,
                20,
            ),
            Ok(BacnetEventParameters::ChangeOfBitstring {
                time_delay_seconds: 0,
                bitmask_unused_bits: 0,
                bitmask: vec![],
                list_of_bitstring_values: vec![],
            })
        );
    }

    #[test]
    fn event_enrollment_change_of_bitstring_decodes_niagara_parameter_shape() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventBitStringValue, BacnetEventParameters, BacnetEventType,
        };

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(0),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![12],
                },
                Value::BitString {
                    unused_bits: 3,
                    bytes: vec![0xa0],
                },
                Value::OpeningTag(2),
                Value::BitString {
                    unused_bits: 2,
                    bytes: vec![0xc0],
                },
                Value::BitString {
                    unused_bits: 0,
                    bytes: vec![0x55],
                },
                Value::ClosingTag(2),
                Value::ClosingTag(0),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(
                &initial,
                BacnetEventType::ChangeOfBitstring,
                13,
            ),
            Ok(BacnetEventParameters::ChangeOfBitstring {
                time_delay_seconds: 12,
                bitmask_unused_bits: 3,
                bitmask: vec![0xa0],
                list_of_bitstring_values: vec![
                    BacnetEventBitStringValue {
                        unused_bits: 2,
                        bytes: vec![0xc0],
                    },
                    BacnetEventBitStringValue {
                        unused_bits: 0,
                        bytes: vec![0x55],
                    },
                ],
            })
        );
    }

    #[test]
    fn event_enrollment_change_of_state_preserves_typed_niagara_property_states() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventParameters, BacnetEventPropertyState, BacnetEventPropertyStateValue,
            BacnetEventType,
        };

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![30],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![2],
                },
                Value::ContextPrimitive {
                    tag_number: 11,
                    bytes: vec![0x01, 0x2c],
                },
                Value::ClosingTag(1),
                Value::ClosingTag(1),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::ChangeOfState, 5),
            Ok(BacnetEventParameters::ChangeOfState {
                time_delay_seconds: 30,
                monitored_states: Vec::new(),
                property_states: vec![
                    BacnetEventPropertyState {
                        choice: 1,
                        value: BacnetEventPropertyStateValue::Enumerated(2),
                    },
                    BacnetEventPropertyState {
                        choice: 11,
                        value: BacnetEventPropertyStateValue::Unsigned(300),
                    },
                ],
            })
        );
    }

    #[test]
    fn event_enrollment_change_of_state_decodes_boolean_and_rejects_duplicate_values() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventParameters, BacnetEventPropertyState, BacnetEventPropertyStateValue,
            BacnetEventType,
        };

        let boolean_state = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: avic_engineering_core::bacnet_application_value::decode_application_values_hex(
                "1e09011e091f1f",
            )
            .unwrap(),
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(
                &boolean_state,
                BacnetEventType::ChangeOfState,
                1
            ),
            Ok(BacnetEventParameters::ChangeOfState {
                time_delay_seconds: 1,
                monitored_states: Vec::new(),
                property_states: vec![BacnetEventPropertyState {
                    choice: 0,
                    value: BacnetEventPropertyStateValue::Boolean(true),
                }],
            })
        );
        let duplicate = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![1],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![2],
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![3],
                },
                Value::ClosingTag(1),
                Value::ClosingTag(1),
            ],
        };
        assert!(decode_event_enrollment_event_parameters(
            &duplicate,
            BacnetEventType::ChangeOfState,
            2
        )
        .is_err());
    }

    #[test]
    fn event_enrollment_parameter_choice_derives_type_without_property_37() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::BacnetEventType;

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(2),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![45],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: 0.75f32.to_bits().to_be_bytes().to_vec(),
                },
                Value::ClosingTag(1),
                Value::ClosingTag(2),
            ],
        };
        assert_eq!(
            decode_event_enrollment_parameter_type(&initial, 1),
            Ok(BacnetEventType::ChangeOfValue)
        );
    }

    #[test]
    fn event_enrollment_cov_parameters_preserve_niagara_time_delay_and_increment() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

        let increment = 0.75f32;
        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(2),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![45],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: increment.to_bits().to_be_bytes().to_vec(),
                },
                Value::ClosingTag(1),
                Value::ClosingTag(2),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::ChangeOfValue, 6,),
            Ok(BacnetEventParameters::ChangeOfValue {
                time_delay_seconds: 45,
                increment: 0.75,
            })
        );
    }

    #[test]
    fn event_enrollment_cov_bitmask_criterion_preserves_unused_bits_and_payload() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(2),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![20],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![3, 0xa0],
                },
                Value::ClosingTag(1),
                Value::ClosingTag(2),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::ChangeOfValue, 10,),
            Ok(BacnetEventParameters::ChangeOfValueBitmask {
                time_delay_seconds: 20,
                unused_bits: 3,
                bitmask: vec![0xa0],
            })
        );
    }

    #[test]
    fn event_enrollment_cov_bitmask_decodes_real_niagara_wire_sequence() {
        use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: avic_engineering_core::bacnet_application_value::decode_application_values_hex(
                "2e09141e0a03a01f2f",
            )
            .unwrap(),
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::ChangeOfValue, 11,),
            Ok(BacnetEventParameters::ChangeOfValueBitmask {
                time_delay_seconds: 20,
                unused_bits: 3,
                bitmask: vec![0xa0],
            })
        );
    }

    #[test]
    fn event_enrollment_cov_parameters_reject_bitmask_criterion_and_invalid_increment() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::BacnetEventType;

        let initial = |criterion_tag, increment: Vec<u8>| BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(2),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![1],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: criterion_tag,
                    bytes: increment,
                },
                Value::ClosingTag(1),
                Value::ClosingTag(2),
            ],
        };
        assert!(decode_event_enrollment_event_parameters(
            &initial(0, vec![0x80]),
            BacnetEventType::ChangeOfValue,
            1,
        )
        .is_err());
        assert!(decode_event_enrollment_event_parameters(
            &initial(1, f32::NAN.to_bits().to_be_bytes().to_vec()),
            BacnetEventType::ChangeOfValue,
            2,
        )
        .is_err());
    }

    #[test]
    fn event_enrollment_floating_limit_preserves_setpoint_reference_and_differences() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{
            BacnetEventDeviceObjectPropertyReference, BacnetEventParameters, BacnetEventType,
        };

        let packed_object = 12u32;
        let packed_device = (8u32 << 22) | 123;
        let real = |value: f32| value.to_bits().to_be_bytes().to_vec();
        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: vec![
                Value::OpeningTag(4),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![15],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: packed_object.to_be_bytes().to_vec(),
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![85],
                },
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: vec![3],
                },
                Value::ContextPrimitive {
                    tag_number: 3,
                    bytes: packed_device.to_be_bytes().to_vec(),
                },
                Value::ClosingTag(1),
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: real(1.25),
                },
                Value::ContextPrimitive {
                    tag_number: 3,
                    bytes: real(2.5),
                },
                Value::ContextPrimitive {
                    tag_number: 4,
                    bytes: real(0.25),
                },
                Value::ClosingTag(4),
            ],
        };
        assert_eq!(
            decode_event_enrollment_event_parameters(&initial, BacnetEventType::FloatingLimit, 12,),
            Ok(BacnetEventParameters::FloatingLimitSetpoint {
                time_delay_seconds: 15,
                setpoint_reference: BacnetEventDeviceObjectPropertyReference {
                    object: BacnetObjectId {
                        object_type: 0,
                        instance: 12
                    },
                    property_identifier: 85,
                    array_index: Some(3),
                    device_instance: Some(123),
                },
                low_diff_limit: 1.25,
                high_diff_limit: 2.5,
                deadband: 0.25,
            })
        );
    }

    #[test]
    fn event_enrollment_out_of_range_parameters_preserve_niagara_time_delay_and_numeric_kind() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{BacnetEventParameters, BacnetEventType};

        let make = |choice, low: Vec<u8>, high: Vec<u8>, deadband: Vec<u8>| {
            BacnetDecodedCreateObjectInitialValue {
                property_id: 83,
                array_index: None,
                priority: None,
                values: vec![
                    Value::OpeningTag(choice),
                    Value::ContextPrimitive {
                        tag_number: 0,
                        bytes: vec![30],
                    },
                    Value::ContextPrimitive {
                        tag_number: 1,
                        bytes: low,
                    },
                    Value::ContextPrimitive {
                        tag_number: 2,
                        bytes: high,
                    },
                    Value::ContextPrimitive {
                        tag_number: 3,
                        bytes: deadband,
                    },
                    Value::ClosingTag(choice),
                ],
            }
        };
        let double_bytes = |value: f64| value.to_bits().to_be_bytes().to_vec();
        let decoded = decode_event_enrollment_event_parameters(
            &make(
                5,
                double_bytes(-10.5),
                double_bytes(90.5),
                double_bytes(1.25),
            ),
            BacnetEventType::OutOfRange,
            7,
        )
        .unwrap();
        assert_eq!(
            decoded,
            BacnetEventParameters::OutOfRange {
                time_delay_seconds: 30,
                low_limit: -10.5,
                high_limit: 90.5,
                deadband: 1.25,
            }
        );

        let double_out_of_range = decode_event_enrollment_event_parameters(
            &make(14, double_bytes(-5.0), double_bytes(5.0), double_bytes(0.5)),
            BacnetEventType::DoubleOutOfRange,
            8,
        )
        .unwrap();
        assert_eq!(
            double_out_of_range,
            BacnetEventParameters::OutOfRange {
                time_delay_seconds: 30,
                low_limit: -5.0,
                high_limit: 5.0,
                deadband: 0.5,
            }
        );

        let signed_decoded = decode_event_enrollment_event_parameters(
            &make(15, vec![0xf6], vec![0x64], vec![0x02]),
            BacnetEventType::SignedOutOfRange,
            8,
        )
        .unwrap();
        assert_eq!(
            signed_decoded,
            BacnetEventParameters::OutOfRange {
                time_delay_seconds: 30,
                low_limit: -10.0,
                high_limit: 100.0,
                deadband: 2.0,
            }
        );

        let unsigned_decoded = decode_event_enrollment_event_parameters(
            &make(16, vec![0x01, 0x00], vec![0x02, 0x00], vec![0x00, 0x05]),
            BacnetEventType::UnsignedOutOfRange,
            9,
        )
        .unwrap();
        assert_eq!(
            unsigned_decoded,
            BacnetEventParameters::OutOfRange {
                time_delay_seconds: 30,
                low_limit: 256.0,
                high_limit: 512.0,
                deadband: 5.0,
            }
        );
    }

    #[test]
    fn event_enrollment_out_of_range_parameters_reject_bad_tags_nan_and_invalid_ranges() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::BacnetEventType;

        let double_bytes = |value: f64| value.to_bits().to_be_bytes().to_vec();
        let make = |fields: Vec<Value>| BacnetDecodedCreateObjectInitialValue {
            property_id: 83,
            array_index: None,
            priority: None,
            values: fields,
        };
        let valid_prefix = vec![
            Value::OpeningTag(5),
            Value::ContextPrimitive {
                tag_number: 0,
                bytes: vec![1],
            },
        ];
        let mut wrong_order = valid_prefix.clone();
        wrong_order.extend([
            Value::ContextPrimitive {
                tag_number: 2,
                bytes: double_bytes(10.0),
            },
            Value::ContextPrimitive {
                tag_number: 1,
                bytes: double_bytes(0.0),
            },
            Value::ContextPrimitive {
                tag_number: 3,
                bytes: double_bytes(1.0),
            },
            Value::ClosingTag(5),
        ]);
        assert!(decode_event_enrollment_event_parameters(
            &make(wrong_order),
            BacnetEventType::OutOfRange,
            2
        )
        .is_err());

        let mut nan_value = valid_prefix;
        nan_value.extend([
            Value::ContextPrimitive {
                tag_number: 1,
                bytes: double_bytes(f64::NAN),
            },
            Value::ContextPrimitive {
                tag_number: 2,
                bytes: double_bytes(10.0),
            },
            Value::ContextPrimitive {
                tag_number: 3,
                bytes: double_bytes(1.0),
            },
            Value::ClosingTag(5),
        ]);
        assert!(decode_event_enrollment_event_parameters(
            &make(nan_value),
            BacnetEventType::OutOfRange,
            3
        )
        .is_err());
    }

    #[test]
    fn event_enrollment_scalar_properties_decode_niagara_enumerations_and_masks() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_server_events::{BacnetEventType, BacnetNotifyType};

        let initial = |property_id, values| BacnetDecodedCreateObjectInitialValue {
            property_id,
            array_index: None,
            priority: None,
            values,
        };
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(3)]), 1),
            Ok(BacnetEventType::CommandFailure)
        );
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(8)]), 1),
            Ok(BacnetEventType::ChangeOfLifeSafety)
        );
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(10)]), 1),
            Ok(BacnetEventType::BufferReady)
        );
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(11)]), 1),
            Ok(BacnetEventType::UnsignedRange)
        );
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(5)]), 1),
            Ok(BacnetEventType::OutOfRange)
        );
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(14)]), 1),
            Ok(BacnetEventType::DoubleOutOfRange)
        );
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(15)]), 1),
            Ok(BacnetEventType::SignedOutOfRange)
        );
        assert_eq!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(16)]), 1),
            Ok(BacnetEventType::UnsignedOutOfRange)
        );
        let command_failure = initial(
            83,
            vec![
                Value::OpeningTag(3),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![1],
                },
                Value::OpeningTag(1),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: 0x0000_0007u32.to_be_bytes().to_vec(),
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![85],
                },
                Value::ClosingTag(1),
                Value::ClosingTag(3),
            ],
        );
        assert_eq!(
            decode_event_enrollment_parameter_type(&command_failure, 4),
            Ok(BacnetEventType::CommandFailure)
        );
        let life_safety = initial(
            83,
            vec![
                Value::OpeningTag(8),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![1],
                },
                Value::OpeningTag(1),
                Value::Enumerated(2),
                Value::ClosingTag(1),
                Value::OpeningTag(2),
                Value::Enumerated(0),
                Value::ClosingTag(2),
                Value::OpeningTag(3),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: 0x0000_0007u32.to_be_bytes().to_vec(),
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![81],
                },
                Value::ClosingTag(3),
                Value::ClosingTag(8),
            ],
        );
        assert_eq!(
            decode_event_enrollment_parameter_type(&life_safety, 5),
            Ok(BacnetEventType::ChangeOfLifeSafety)
        );
        let deprecated_buffer_ready = initial(
            83,
            vec![
                Value::OpeningTag(7),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![32],
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![7],
                },
                Value::ClosingTag(7),
            ],
        );
        assert_eq!(
            decode_event_enrollment_parameter_type(&deprecated_buffer_ready, 5),
            Ok(BacnetEventType::BufferReady)
        );
        assert_eq!(
            decode_event_enrollment_event_parameters(
                &deprecated_buffer_ready,
                BacnetEventType::BufferReady,
                5,
            ),
            Ok(BacnetEventParameters::BufferReady {
                notification_threshold: 32,
                previous_notification_count: 7,
            })
        );
        let buffer_ready = initial(
            83,
            vec![
                Value::OpeningTag(10),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![32],
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![7],
                },
                Value::ClosingTag(10),
            ],
        );
        assert_eq!(
            decode_event_enrollment_parameter_type(&buffer_ready, 5),
            Ok(BacnetEventType::BufferReady)
        );
        let unsigned_range = initial(
            83,
            vec![
                Value::OpeningTag(11),
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![1],
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![2],
                },
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: vec![3],
                },
                Value::ClosingTag(11),
            ],
        );
        assert_eq!(
            decode_event_enrollment_parameter_type(&unsigned_range, 6),
            Ok(BacnetEventType::UnsignedRange)
        );
        assert_eq!(
            decode_event_enrollment_notify_type(&initial(72, vec![Value::Enumerated(2)]), 2),
            Ok(BacnetNotifyType::AckNotification)
        );
        assert_eq!(
            decode_event_enrollment_transition_mask(
                &initial(
                    35,
                    vec![Value::BitString {
                        unused_bits: 5,
                        bytes: vec![0xa0]
                    }]
                ),
                3
            ),
            Ok(0b101)
        );
        assert_eq!(
            decode_event_enrollment_notification_class(
                &initial(
                    17,
                    vec![Value::ObjectIdentifier {
                        object_type: 15,
                        instance: 9
                    }]
                ),
                5
            ),
            Ok(BacnetObjectId {
                object_type: 15,
                instance: 9
            })
        );
    }

    #[test]
    fn event_enrollment_scalar_properties_reject_unknown_or_lossy_values() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let initial = |property_id, values| BacnetDecodedCreateObjectInitialValue {
            property_id,
            array_index: None,
            priority: None,
            values,
        };
        assert!(
            decode_event_enrollment_event_type(&initial(37, vec![Value::Enumerated(19)]), 1)
                .is_err()
        );
        assert!(
            decode_event_enrollment_notify_type(&initial(72, vec![Value::Enumerated(3)]), 2)
                .is_err()
        );
        assert!(decode_event_enrollment_transition_mask(
            &initial(
                35,
                vec![Value::BitString {
                    unused_bits: 5,
                    bytes: vec![0xa1]
                }]
            ),
            3
        )
        .is_err());
        assert!(decode_event_enrollment_notification_class(
            &initial(
                17,
                vec![Value::ObjectIdentifier {
                    object_type: 8,
                    instance: 9
                }]
            ),
            5
        )
        .is_err());
    }

    #[test]
    fn event_enrollment_property_reference_decodes_niagara_device_object_property_reference() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let packed_device = (8u32 << 22) | 123;
        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 78,
            array_index: None,
            priority: None,
            values: vec![
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: 12u32.to_be_bytes().to_vec(),
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![85],
                },
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: vec![2],
                },
                Value::ContextPrimitive {
                    tag_number: 3,
                    bytes: packed_device.to_be_bytes().to_vec(),
                },
            ],
        };
        let (object, property) =
            decode_event_enrollment_object_property_reference(&initial, 123, 3).unwrap();
        assert_eq!(
            object,
            BacnetObjectId {
                object_type: 0,
                instance: 12
            }
        );
        assert_eq!(property.property_identifier, 85);
        assert_eq!(property.array_index, Some(2));
    }

    #[test]
    fn event_enrollment_property_reference_rejects_wrong_device_or_tag_order() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let packed_other_device = (8u32 << 22) | 124;
        let mut initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 78,
            array_index: None,
            priority: None,
            values: vec![
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: 12u32.to_be_bytes().to_vec(),
                },
                Value::ContextPrimitive {
                    tag_number: 1,
                    bytes: vec![85],
                },
                Value::ContextPrimitive {
                    tag_number: 3,
                    bytes: packed_other_device.to_be_bytes().to_vec(),
                },
            ],
        };
        assert!(decode_event_enrollment_object_property_reference(&initial, 123, 4).is_err());

        initial.values.swap(0, 1);
        assert!(decode_event_enrollment_object_property_reference(&initial, 123, 4).is_err());
    }

    #[test]
    fn notification_class_recipient_list_decodes_niagara_device_destination() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 102,
            array_index: None,
            priority: None,
            values: vec![
                Value::BitString {
                    unused_bits: 1,
                    bytes: vec![0x80],
                },
                Value::Time([8, 0, 0, 0]),
                Value::Time([17, 0, 0, 0]),
                Value::ObjectIdentifier {
                    object_type: 8,
                    instance: 123,
                },
                Value::Unsigned(9),
                Value::Boolean(true),
                Value::BitString {
                    unused_bits: 5,
                    bytes: vec![0xe0],
                },
            ],
        };
        let recipients = decode_notification_class_recipients(&initial, 4).unwrap();
        assert_eq!(recipients.len(), 1);
        assert_eq!(recipients[0].device_instance, 123);
        assert_eq!(recipients[0].process_identifier, 9);
        assert_eq!(recipients[0].valid_days_mask, 0b0000001);
        assert_eq!(recipients[0].from_minutes, 480);
        assert_eq!(recipients[0].to_minutes, 1020);
        assert_eq!(recipients[0].transitions_mask, 0b111);
        assert!(recipients[0].issue_confirmed_notifications);
    }

    #[test]
    fn notification_class_recipient_list_rejects_lossy_or_ambiguous_destinations() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let mut initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 102,
            array_index: None,
            priority: None,
            values: vec![
                Value::BitString {
                    unused_bits: 1,
                    bytes: vec![0x80],
                },
                Value::Time([8, 0, 1, 0]),
                Value::Time([17, 0, 0, 0]),
                Value::ObjectIdentifier {
                    object_type: 8,
                    instance: 123,
                },
                Value::Unsigned(9),
                Value::Boolean(true),
                Value::BitString {
                    unused_bits: 5,
                    bytes: vec![0xe0],
                },
            ],
        };
        assert!(decode_notification_class_recipients(&initial, 4).is_err());

        initial.values[1] = Value::Time([8, 0, 0, 0]);
        initial.values[3] = Value::ObjectIdentifier {
            object_type: 0,
            instance: 123,
        };
        assert!(decode_notification_class_recipients(&initial, 4).is_err());

        initial.values.truncate(6);
        assert!(decode_notification_class_recipients(&initial, 4).is_err());
    }

    #[test]
    fn lifecycle_transaction_id_is_retry_stable_but_distinguishes_object_reuse() {
        let event = BacnetObjectLifecycleAuditEvent {
            principal_id: "operator".into(),
            station_id: "station".into(),
            station_generation: 7,
            lease_epoch: 3,
            peer_id: "192.0.2.10:47808".into(),
            operation: BacnetObjectLifecycleOperation::Create,
            object: BacnetObjectId {
                object_type: 6,
                instance: 12,
            },
            outcome: "accepted".into(),
            reason: "CreateObject rpc_id=11111111-1111-4111-8111-111111111111".into(),
        };
        let retry = event.clone();
        let later_reuse = BacnetObjectLifecycleAuditEvent {
            reason: "CreateObject rpc_id=22222222-2222-4222-8222-222222222222".into(),
            ..event.clone()
        };
        assert_eq!(
            stable_bacnet_server_lifecycle_transaction_id(&event),
            stable_bacnet_server_lifecycle_transaction_id(&retry)
        );
        assert_ne!(
            stable_bacnet_server_lifecycle_transaction_id(&event),
            stable_bacnet_server_lifecycle_transaction_id(&later_reuse)
        );
        let delete = BacnetObjectLifecycleAuditEvent {
            operation: BacnetObjectLifecycleOperation::Delete,
            reason: "DeleteObject rpc_id=11111111-1111-4111-8111-111111111111".into(),
            ..event.clone()
        };
        assert_ne!(
            stable_bacnet_server_lifecycle_transaction_id(&event),
            stable_bacnet_server_lifecycle_transaction_id(&delete)
        );
    }

    #[test]
    fn create_object_creator_errors_keep_niagara_error_class_code_and_index() {
        assert_eq!(
            map_object_create_failure(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::UnknownObjectType,
                first_failed_element_number: 0,
            }),
            BacnetServerRpcOutcome::CreateObjectError {
                error_class: 1,
                error_code: 36,
                first_failed_element_number: 0,
            }
        );
        assert_eq!(
            map_object_create_failure(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::UnknownInitialValueProperty,
                first_failed_element_number: 2,
            }),
            BacnetServerRpcOutcome::CreateObjectError {
                error_class: 2,
                error_code: 32,
                first_failed_element_number: 2,
            }
        );
        assert_eq!(
            map_object_create_failure(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::InitialValueNotSupported,
                first_failed_element_number: 3,
            }),
            BacnetServerRpcOutcome::CreateObjectError {
                error_class: 2,
                error_code: 40,
                first_failed_element_number: 3,
            }
        );
    }

    #[test]
    fn create_object_initial_values_decode_as_typed_bacnet_values() {
        let request = BacnetCreateObjectApduRequest {
            object_type: 6,
            requested_instance: Some(23),
            initial_values: vec![BacnetCreateObjectInitialValue {
                property_id: 77,
                array_index: None,
                priority: None,
                application_data_hex: "2107".into(),
            }],
        };
        let decoded = request.decode_initial_values().unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].property_id, 77);
        assert_eq!(
            decoded[0].values,
            vec![
                avic_engineering_core::bacnet_application_value::BacnetApplicationValue::Unsigned(
                    7
                )
            ]
        );
    }

    #[test]
    fn create_object_weekly_schedule_initial_value_preserves_nested_tags() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_creator_decode::BacnetCreatorNode;

        // BACnet DailySchedule [0]: 06:00 -> TRUE. The C Worker transports
        // the complete PropertyValue application data; Rust must retain the
        // constructed boundary instead of flattening it into a scalar.
        let request = BacnetCreateObjectApduRequest {
            object_type: 17,
            requested_instance: Some(31),
            initial_values: vec![BacnetCreateObjectInitialValue {
                property_id: 123,
                array_index: None,
                priority: None,
                application_data_hex: "0eb406000000110f".into(),
            }],
        };

        let decoded = request.decode_initial_values().unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].property_id, 123);
        assert_eq!(
            decoded[0].values,
            vec![
                Value::OpeningTag(0),
                Value::Time([6, 0, 0, 0]),
                Value::Boolean(true),
                Value::ClosingTag(0),
            ]
        );

        let tree =
            avic_engineering_core::bacnet_creator_decode::decode_creator_values(&decoded[0].values)
                .unwrap();
        assert_eq!(
            tree,
            BacnetCreatorNode::Constructed {
                tag_number: 0,
                children: vec![
                    BacnetCreatorNode::Value(Value::Time([6, 0, 0, 0])),
                    BacnetCreatorNode::Value(Value::Boolean(true)),
                ],
            }
        );
    }

    #[test]
    fn niagara_schedule_numeric_type_inference_and_value_decode_match_bytecode() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_creator_decode::BacnetCreatorNode;
        use avic_engineering_core::bacnet_server_schedule::{
            niagara_schedule_value_type_from_application_tag, ScheduleValue, ScheduleValueType,
        };

        // BScheduleCreator maps application tag 5 to NumericSchedule, while
        // ScheduleSupport0.decodeTimeValueNumeric accepts only REAL tag 4.
        assert_eq!(
            niagara_schedule_value_type_from_application_tag(5),
            Some(ScheduleValueType::Real)
        );
        let double = BacnetCreatorNode::Value(Value::Double(12.5));
        assert_eq!(
            schedule_value_from_node(&double, ScheduleValueType::Real),
            None
        );

        let real = BacnetCreatorNode::Value(Value::Real(12.5));
        assert_eq!(
            schedule_value_from_node(&real, ScheduleValueType::Real),
            Some(ScheduleValue::Real(12.5))
        );
    }

    #[test]
    fn schedule_effective_period_decodes_niagara_unspecified_date_boundary() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;
        use avic_engineering_core::bacnet_creator_decode::BacnetCreatorNode;
        use avic_engineering_core::bacnet_server_schedule::ScheduleDate;

        let unspecified = BacnetCreatorNode::Value(Value::Date([255, 255, 255, 255]));
        assert_eq!(
            schedule_date_from_node(&unspecified),
            Some(ScheduleDate {
                year: 2155,
                month: 255,
                day: 255,
            })
        );

        let partially_unspecified = BacnetCreatorNode::Value(Value::Date([126, 255, 1, 255]));
        assert_eq!(schedule_date_from_node(&partially_unspecified), None);
    }

    #[test]
    fn calendar_date_list_decodes_date_date_range_and_week_n_day_choices() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let initial = BacnetDecodedCreateObjectInitialValue {
            property_id: 23,
            array_index: None,
            priority: None,
            values: vec![
                Value::ContextPrimitive {
                    tag_number: 0,
                    bytes: vec![126, 12, 25, 255],
                },
                Value::OpeningTag(1),
                Value::Date([126, 1, 1, 255]),
                Value::Date([126, 12, 31, 255]),
                Value::ClosingTag(1),
                Value::ContextPrimitive {
                    tag_number: 2,
                    bytes: vec![255, 6, 1],
                },
            ],
        };
        assert_eq!(
            decode_calendar_date_list(&initial, 1),
            Ok(vec![
                BacnetCalendarEntry::Date {
                    date: BacnetCalendarDate {
                        year: 126,
                        month: 12,
                        day: 25,
                        weekday: 255,
                    },
                },
                BacnetCalendarEntry::DateRange {
                    start: BacnetCalendarDate {
                        year: 126,
                        month: 1,
                        day: 1,
                        weekday: 255,
                    },
                    end: BacnetCalendarDate {
                        year: 126,
                        month: 12,
                        day: 31,
                        weekday: 255,
                    },
                },
                BacnetCalendarEntry::WeekNDay {
                    month: 255,
                    week: 6,
                    weekday: 1,
                },
            ])
        );

        let wire_values =
            avic_engineering_core::bacnet_application_value::decode_application_values_hex(
                "0c7e0c19ff1ea47e0101ffa47e0c1fff1f2bff0601",
            )
            .unwrap();
        let from_wire = BacnetDecodedCreateObjectInitialValue {
            property_id: 23,
            array_index: None,
            priority: None,
            values: wire_values,
        };
        assert_eq!(
            decode_calendar_date_list(&from_wire, 2),
            decode_calendar_date_list(&initial, 2)
        );

        let single = BacnetDecodedCreateObjectInitialValue {
            values: vec![Value::ContextPrimitive {
                tag_number: 0,
                bytes: vec![126, 12, 25, 255],
            }],
            ..initial.clone()
        };
        assert_eq!(
            decode_calendar_date_list(&single, 2),
            Ok(vec![BacnetCalendarEntry::Date {
                date: BacnetCalendarDate {
                    year: 126,
                    month: 12,
                    day: 25,
                    weekday: 255,
                },
            }])
        );
    }

    #[test]
    fn calendar_date_list_rejects_malformed_entries_and_array_targets() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let malformed = BacnetDecodedCreateObjectInitialValue {
            property_id: 23,
            array_index: None,
            priority: None,
            values: vec![Value::ContextPrimitive {
                tag_number: 0,
                bytes: vec![126, 13, 25, 255],
            }],
        };
        assert_eq!(
            decode_calendar_date_list(&malformed, 3),
            Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::CalendarInvalidDescriptor,
                first_failed_element_number: 3,
            })
        );
        let indexed = BacnetDecodedCreateObjectInitialValue {
            array_index: Some(0),
            ..malformed
        };
        assert!(decode_calendar_date_list(&indexed, 4).is_err());
    }

    #[test]
    fn notification_class_priority_initial_value_decodes_three_unsigned_priorities() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let value = BacnetDecodedCreateObjectInitialValue {
            property_id: 86,
            array_index: None,
            priority: None,
            values: vec![Value::Unsigned(4), Value::Unsigned(8), Value::Unsigned(12)],
        };
        assert_eq!(
            decode_notification_class_priorities(&value, 1),
            Ok([4, 8, 12])
        );
    }

    #[test]
    fn notification_class_priority_initial_value_rejects_out_of_range_and_wrong_shape() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let out_of_range = BacnetDecodedCreateObjectInitialValue {
            property_id: 86,
            array_index: None,
            priority: None,
            values: vec![
                Value::Unsigned(4),
                Value::Unsigned(256),
                Value::Unsigned(12),
            ],
        };
        assert_eq!(
            decode_notification_class_priorities(&out_of_range, 2),
            Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
                first_failed_element_number: 2,
            })
        );
        let wrong_shape = BacnetDecodedCreateObjectInitialValue {
            values: vec![Value::Unsigned(4)],
            ..out_of_range
        };
        assert!(decode_notification_class_priorities(&wrong_shape, 3).is_err());
    }

    #[test]
    fn notification_class_recipient_list_accepts_empty_niagara_list() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        // An empty BACnet SEQUENCE OF is represented by an empty constructed
        // value. Niagara's BBacnetDestination reader returns an empty list.
        let value = BacnetDecodedCreateObjectInitialValue {
            property_id: 102,
            array_index: None,
            priority: None,
            values: vec![Value::OpeningTag(0), Value::ClosingTag(0)],
        };
        assert_eq!(decode_notification_class_recipients(&value, 1), Ok(vec![]));
    }

    #[test]
    fn notification_class_ack_required_bitstring_maps_bacnet_transition_order() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let value = BacnetDecodedCreateObjectInitialValue {
            property_id: 1,
            array_index: None,
            priority: None,
            // BACnet bit order is ToOffnormal, ToFault, ToNormal.
            values: vec![Value::BitString {
                unused_bits: 5,
                bytes: vec![0b1010_0000],
            }],
        };
        assert_eq!(decode_notification_class_ack_required(&value, 1), Ok(0b101));
    }

    #[test]
    fn notification_class_ack_required_rejects_non_three_bit_values() {
        use avic_engineering_core::bacnet_application_value::BacnetApplicationValue as Value;

        let value = BacnetDecodedCreateObjectInitialValue {
            property_id: 1,
            array_index: None,
            priority: None,
            values: vec![Value::BitString {
                unused_bits: 4,
                bytes: vec![0b1010_0000],
            }],
        };
        assert_eq!(
            decode_notification_class_ack_required(&value, 4),
            Err(BacnetObjectCreateFailure {
                error: BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
                first_failed_element_number: 4,
            })
        );
    }

    #[test]
    fn create_object_initial_value_count_is_bounded_before_decoding() {
        let request = BacnetCreateObjectApduRequest {
            object_type: 6,
            requested_instance: None,
            initial_values: (0..=BACNET_CREATE_OBJECT_MAX_INITIAL_VALUES)
                .map(|_| BacnetCreateObjectInitialValue {
                    property_id: 77,
                    array_index: None,
                    priority: None,
                    application_data_hex: "not-hex".into(),
                })
                .collect(),
        };
        assert_eq!(
            request.decode_initial_values(),
            Err(BacnetCreateObjectInitialValueDecodeFailure {
                element_number: 65,
                error: avic_engineering_core::bacnet_application_value::BacnetApplicationValueDecodeError::TooManyValues,
            })
        );
    }

    #[test]
    fn create_object_rejects_repeated_property_value_target_but_allows_distinct_array_items() {
        let duplicate = BacnetCreateObjectApduRequest {
            object_type: 6,
            requested_instance: None,
            initial_values: vec![
                BacnetCreateObjectInitialValue {
                    property_id: 87,
                    array_index: Some(0),
                    priority: None,
                    application_data_hex: "2101".into(),
                },
                BacnetCreateObjectInitialValue {
                    property_id: 87,
                    array_index: Some(0),
                    priority: None,
                    application_data_hex: "2102".into(),
                },
            ],
        };
        assert_eq!(duplicate.duplicate_initial_value_target(), Some(2));

        let distinct_array_items = BacnetCreateObjectApduRequest {
            initial_values: vec![
                BacnetCreateObjectInitialValue {
                    property_id: 87,
                    array_index: Some(0),
                    priority: None,
                    application_data_hex: "2101".into(),
                },
                BacnetCreateObjectInitialValue {
                    property_id: 87,
                    array_index: Some(1),
                    priority: None,
                    application_data_hex: "2102".into(),
                },
            ],
            ..duplicate
        };
        assert_eq!(distinct_array_items.duplicate_initial_value_target(), None);
    }

    #[test]
    fn create_object_payload_decode_is_separate_from_creator_property_checks() {
        let request = BacnetCreateObjectApduRequest {
            object_type: 6,
            requested_instance: None,
            initial_values: vec![BacnetCreateObjectInitialValue {
                property_id: 999,
                array_index: None,
                priority: None,
                application_data_hex: "2107".into(),
            }],
        };
        let decoded = decode_create_initial_values(&request).unwrap();
        assert_eq!(decoded[0].property_id, 999);
        assert_eq!(
            decoded[0].values,
            vec![
                avic_engineering_core::bacnet_application_value::BacnetApplicationValue::Unsigned(
                    7
                )
            ]
        );
    }

    #[test]
    fn create_object_initial_value_decode_failure_preserves_one_based_index() {
        let request = BacnetCreateObjectApduRequest {
            object_type: 6,
            requested_instance: None,
            initial_values: vec![
                BacnetCreateObjectInitialValue {
                    property_id: 77,
                    array_index: None,
                    priority: None,
                    application_data_hex: "2107".into(),
                },
                BacnetCreateObjectInitialValue {
                    property_id: 78,
                    array_index: None,
                    priority: None,
                    application_data_hex: "25".into(),
                },
            ],
        };
        assert_eq!(
            request.decode_initial_values().unwrap_err().element_number,
            2
        );
    }

    #[test]
    fn atomic_write_apdu_payload_uses_station_revision_not_client_revision() {
        let parsed = serde_json::from_value::<AtomicWriteFileApduRequest>(serde_json::json!({
            "access": "stream",
            "object": { "object_type": 10, "instance": 5 },
            "start_position": 3,
            "file_data": [1, 2, 3]
        }))
        .expect("valid stream request");
        assert!(matches!(
            parsed,
            AtomicWriteFileApduRequest::Stream {
                start_position: 3,
                file_data,
                ..
            } if file_data == vec![1, 2, 3]
        ));
    }

    #[test]
    fn atomic_write_apdu_rejects_worker_or_client_revision_and_unknown_fields() {
        let with_revision =
            serde_json::from_value::<AtomicWriteFileApduRequest>(serde_json::json!({
                "access": "stream",
                "object": { "object_type": 10, "instance": 5 },
                "start_position": 0,
                "file_data": [1],
                "expected_content_revision": 9
            }));
        assert!(with_revision.is_err());

        let with_unknown =
            serde_json::from_value::<AtomicWriteFileApduRequest>(serde_json::json!({
                "access": "stream",
                "object": { "object_type": 10, "instance": 5 },
                "start_position": 0,
                "file_data": [1],
                "path": "/tmp/attacker-controlled"
            }));
        assert!(with_unknown.is_err());
    }

    #[test]
    fn atomic_write_record_access_decodes_but_remains_unsupported_like_niagara() {
        let parsed = serde_json::from_value::<AtomicWriteFileApduRequest>(serde_json::json!({
            "access": "record",
            "object": { "object_type": 10, "instance": 5 },
            "start_record": 0,
            "file_record_data": [[1, 2], [3, 4]]
        }));
        assert!(matches!(
            parsed,
            Ok(AtomicWriteFileApduRequest::Record {
                start_record: 0,
                file_record_data,
                ..
            }) if file_record_data.len() == 2
        ));
    }

    #[test]
    fn atomic_read_file_rejects_snapshot_from_previous_station_generation() {
        let snapshot = BacnetFileContentSnapshot {
            binding: avic_engineering_core::bacnet_server_contract::BacnetServerFileBinding {
                station_id: "station-a".to_owned(),
                file_id: "backup.station".to_owned(),
                generation: 12,
            },
            content_revision: 4,
            stream_data: Some(b"old-generation".to_vec()),
            records: None,
        };
        assert!(bacnet_file_snapshot_matches_station(
            &snapshot,
            "station-a",
            12
        ));
        assert!(!bacnet_file_snapshot_matches_station(
            &snapshot,
            "station-a",
            13
        ));
        assert!(!bacnet_file_snapshot_matches_station(
            &snapshot,
            "station-b",
            12
        ));
        assert!(!bacnet_file_snapshot_matches_station(
            &snapshot,
            "station-a",
            0
        ));
    }

    #[test]
    fn niagara_atomic_file_read_errors_keep_protocol_error_mapping() {
        assert_eq!(
            map_file_read_error(BacnetFileTransferError::UnknownFile),
            BacnetServerRpcOutcome::Error {
                error_class: 1,
                error_code: 31,
            }
        );
        assert_eq!(
            map_file_read_error(BacnetFileTransferError::AccessMethodMismatch),
            BacnetServerRpcOutcome::Error {
                error_class: 5,
                error_code: 10,
            }
        );
        assert_eq!(
            map_file_read_error(BacnetFileTransferError::InvalidRange),
            BacnetServerRpcOutcome::Error {
                error_class: 5,
                error_code: 11,
            }
        );
        assert_eq!(
            map_file_read_error(BacnetFileTransferError::TransferTooLarge),
            BacnetServerRpcOutcome::Reject { reason: 6 }
        );
        assert_eq!(
            map_file_read_error(BacnetFileTransferError::StaleContentRevision),
            BacnetServerRpcOutcome::Abort { reason: 0 }
        );
    }

    #[test]
    fn niagara_atomic_file_write_errors_keep_protocol_error_mapping() {
        assert_eq!(
            map_file_write_error(BacnetFileTransferError::UnknownFile),
            BacnetServerRpcOutcome::Error {
                error_class: 1,
                error_code: 31,
            }
        );
        assert_eq!(
            map_file_write_error(BacnetFileTransferError::AccessMethodMismatch),
            BacnetServerRpcOutcome::Error {
                error_class: 5,
                error_code: 10,
            }
        );
        assert_eq!(
            map_file_write_error(BacnetFileTransferError::InvalidRange),
            BacnetServerRpcOutcome::Error {
                error_class: 5,
                error_code: 11,
            }
        );
        assert_eq!(
            map_file_write_error(BacnetFileTransferError::ReadOnly),
            BacnetServerRpcOutcome::Error {
                error_class: 5,
                error_code: 5,
            }
        );
        assert_eq!(
            map_file_write_error(BacnetFileTransferError::TransferTooLarge),
            BacnetServerRpcOutcome::Reject { reason: 6 }
        );
        assert_eq!(
            map_file_write_error(BacnetFileTransferError::StaleBinding),
            BacnetServerRpcOutcome::Abort { reason: 0 }
        );
    }

    #[test]
    fn internal_store_failures_never_become_protocol_success() {
        let mapped = map_service_error(BacnetServerServiceError::WriteProperty(
            BacnetServerWriteError::AuditUnavailable("store offline".into()),
        ));
        assert_eq!(mapped, BacnetServerRpcOutcome::Abort { reason: 0 });
        assert_eq!(
            map_service_error(BacnetServerServiceError::ReadProperty(
                avic_engineering_core::bacnet_server_read::BacnetReadPropertyError::UnknownProperty,
            )),
            BacnetServerRpcOutcome::Error {
                error_class: 2,
                error_code: 32,
            }
        );
    }

    fn device_handler_test_request(
        service: BacnetServerRpcService,
        decoded_request: serde_json::Value,
    ) -> BacnetServerRpcRequest {
        BacnetServerRpcRequest {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: "9f3c6b7a-8d21-4a56-b789-1234567890ab".to_owned(),
            invoke_id: 7,
            transport: crate::bacnet_server_rpc::BacnetServerRpcTransport::BacnetIp,
            source: "192.0.2.10".to_owned(),
            source_port: 47_808,
            station_generation: 13,
            worker_epoch: 9,
            deadline_budget_ms: 1_000,
            service,
            decoded_request,
        }
    }

    fn device_handler_test_principal() -> BacnetWritePrincipal {
        BacnetWritePrincipal {
            principal_id: "admin".to_owned(),
            station_id: "station-a".to_owned(),
            expected_station_generation: 13,
            lease_epoch: 9,
        }
    }

    #[test]
    fn niagara_backup_file_access_timestamp_is_durably_committed() {
        use avic_engineering_core::bacnet_server_device::BacnetBackupRestorePhase;
        use std::sync::{Arc, Mutex};

        let backup_file = BacnetObjectId {
            object_type: 10,
            instance: 41,
        };
        let mut state = BacnetDeviceHandlerState::new(13);
        assert!(state.set_backup_file_id(Some(backup_file)));
        state.backup_restore = BacnetBackupRestorePhase::BackupStarted {
            principal_id: "admin".to_owned(),
            peer_id: "192.0.2.10:47808".to_owned(),
            generation: 13,
        };

        let commits = Arc::new(Mutex::new(Vec::new()));
        let committed = Arc::clone(&commits);
        let mut handler = DeviceHandlerRuntime {
            state,
            authorize: Box::new(|_, _| Ok(())),
            verify_password: Box::new(|_, _| Ok(())),
            commit: Box::new(move |state, event, intent| {
                committed
                    .lock()
                    .unwrap()
                    .push((state.clone(), event.clone(), intent.clone()));
                Ok(())
            }),
            clock: Box::new(|| Ok(123_000)),
            warm_restart_supported: false,
        };
        let request = device_handler_test_request(
            BacnetServerRpcService::AtomicReadFile,
            serde_json::json!({
                "access": "stream",
                "object": {"object_type": 10, "instance": 41},
                "start_position": 0,
                "requested_octet_count": 32
            }),
        );

        note_backup_file_communication(&mut handler, &request, &device_handler_test_principal())
            .unwrap();

        assert_eq!(
            handler.state.last_backup_communication_unix_ms(),
            Some(123_000)
        );
        let commits = commits.lock().unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].1.operation, "backup_file_communication");
        assert_eq!(commits[0].2, None);
    }

    #[test]
    fn dcc_dispatch_commits_state_audit_and_runtime_gate_before_ack() {
        use std::sync::{Arc, Mutex};

        let commits = Arc::new(Mutex::new(Vec::new()));
        let committed = Arc::clone(&commits);
        let mut handler = DeviceHandlerRuntime {
            state: BacnetDeviceHandlerState::new(13),
            authorize: Box::new(|_, _| Ok(())),
            verify_password: Box::new(|_, password| {
                if password == Some("secret") {
                    Ok(())
                } else {
                    Err("invalid DeviceCommunicationControl password".to_owned())
                }
            }),
            commit: Box::new(move |state, event, intent| {
                committed.lock().unwrap().push((
                    state.communication.clone(),
                    event.operation.clone(),
                    intent,
                ));
                Ok(())
            }),
            clock: Box::new(|| Ok(1_000)),
            warm_restart_supported: false,
        };
        let mut runtime = StationRuntime::new("station-a", 13).unwrap();
        runtime.start().unwrap();
        let request = device_handler_test_request(
            BacnetServerRpcService::DeviceCommunicationControl,
            serde_json::json!({
                "mode": "disable_initiation",
                "duration_minutes": 5,
                "password": "secret"
            }),
        );

        let response = dispatch_device_handler(
            &mut handler,
            &mut runtime,
            &request,
            &device_handler_test_principal(),
        );

        assert!(matches!(
            response.outcome,
            BacnetServerRpcOutcome::Ack { .. }
        ));
        assert!(!runtime
            .bacnet_device_communication_state()
            .permits_initiation());
        let commits = commits.lock().unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].2, None);
        assert_eq!(commits[0].1, "device_communication_disable_initiation");
    }

    #[test]
    fn niagara_create_object_gates_map_to_dynamic_creation_not_supported() {
        use avic_engineering_core::bacnet_server_object_lifecycle::BacnetObjectLifecycleError;

        for error in [
            BacnetObjectLifecycleError::CreateDisabled,
            BacnetObjectLifecycleError::UnsupportedCreator,
        ] {
            assert_eq!(
                map_object_lifecycle_error(error),
                BacnetServerRpcOutcome::Error {
                    error_class: 1,
                    error_code: 4,
                }
            );
        }

        // Niagara checks the standard object-type registry before the
        // createEnabled flag. Unknown types must not be collapsed into the
        // dynamicCreationNotSupported response used for known types.
        assert_eq!(
            map_object_lifecycle_error(BacnetObjectLifecycleError::UnknownObjectType),
            BacnetServerRpcOutcome::Error {
                error_class: 1,
                error_code: 36,
            }
        );
    }

    #[test]
    fn create_object_failure_preserves_one_based_initial_value_index() {
        let outcome = map_object_create_failure(BacnetObjectCreateFailure {
            error: BacnetObjectLifecycleError::CalendarInvalidDescriptor,
            first_failed_element_number: 3,
        });
        assert_eq!(
            outcome,
            BacnetServerRpcOutcome::CreateObjectError {
                error_class: 2,
                error_code: 9,
                first_failed_element_number: 3,
            }
        );

        let request_level = map_object_create_failure(BacnetObjectCreateFailure {
            error: BacnetObjectLifecycleError::UnsupportedCreator,
            first_failed_element_number: 0,
        });
        assert_eq!(
            request_level,
            BacnetServerRpcOutcome::CreateObjectError {
                error_class: 1,
                error_code: 4,
                first_failed_element_number: 0,
            }
        );
    }

    #[test]
    fn niagara_delete_object_gates_map_to_object_deletion_not_permitted() {
        use avic_engineering_core::bacnet_server_object_lifecycle::BacnetObjectLifecycleError;

        for error in [
            BacnetObjectLifecycleError::DeleteDisabled,
            BacnetObjectLifecycleError::UnsupportedDeletor,
            BacnetObjectLifecycleError::DeviceObjectNotDeletable,
        ] {
            assert_eq!(
                map_object_lifecycle_error(error),
                BacnetServerRpcOutcome::Error {
                    error_class: 1,
                    error_code: 23,
                }
            );
        }
    }

    #[test]
    fn typed_calendar_and_schedule_creator_errors_map_to_bacnet_errors() {
        use avic_engineering_core::bacnet_server_object_lifecycle::BacnetObjectLifecycleError;

        assert_eq!(
            map_object_lifecycle_error(BacnetObjectLifecycleError::CalendarDuplicateObjectId),
            BacnetServerRpcOutcome::Error {
                error_class: 1,
                error_code: 24
            }
        );
        assert_eq!(
            map_object_lifecycle_error(BacnetObjectLifecycleError::ScheduleInvalidDescriptor),
            BacnetServerRpcOutcome::Error {
                error_class: 2,
                error_code: 9
            }
        );
    }

    #[test]
    fn all_typed_niagara_creator_errors_have_explicit_bacnet_mappings() {
        use avic_engineering_core::bacnet_server_object_lifecycle::BacnetObjectLifecycleError;

        for error in [
            BacnetObjectLifecycleError::NotificationClassDuplicateObjectId,
            BacnetObjectLifecycleError::EventEnrollmentDuplicateObjectId,
            BacnetObjectLifecycleError::TrendLogDuplicateObjectId,
        ] {
            assert_eq!(
                map_object_lifecycle_error(error),
                BacnetServerRpcOutcome::Error {
                    error_class: 1,
                    error_code: 24
                }
            );
        }
        for error in [
            BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
            BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
            BacnetObjectLifecycleError::TrendLogInvalidDescriptor,
        ] {
            assert_eq!(
                map_object_lifecycle_error(error),
                BacnetServerRpcOutcome::Error {
                    error_class: 2,
                    error_code: 9
                }
            );
        }
    }

    #[test]
    fn niagara_disabled_communication_maps_to_service_request_denied_code_83() {
        assert_eq!(
            device_handler_error_outcome(&BacnetDeviceHandlerError::CommunicationDisabled),
            BacnetServerRpcOutcome::Error {
                error_class: 5,
                error_code: 83,
            }
        );
    }

    #[test]
    fn niagara_reinitialize_checks_license_then_password_then_reinitialize_policy() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let authorize_order = Arc::clone(&order);
        let password_order = Arc::clone(&order);
        let mut handler = DeviceHandlerRuntime {
            state: BacnetDeviceHandlerState::new(13),
            authorize: Box::new(move |_, authorization| {
                let step = if authorization.requires_export_license {
                    "export_license"
                } else if authorization.requires_reinitialize_allowed {
                    "reinitialize_allowed"
                } else {
                    "operation_authorization"
                };
                authorize_order.lock().unwrap().push(step);
                Ok(())
            }),
            verify_password: Box::new(move |_, _| {
                password_order.lock().unwrap().push("password");
                Ok(())
            }),
            commit: Box::new(|_, _, _| Ok(())),
            clock: Box::new(|| Ok(1_000)),
            warm_restart_supported: false,
        };
        let mut runtime = StationRuntime::new("station-a", 13).unwrap();
        runtime.start().unwrap();
        let request = device_handler_test_request(
            BacnetServerRpcService::ReinitializeDevice,
            serde_json::json!({
                "operation": "start_backup",
                "password": "secret"
            }),
        );

        let response = dispatch_device_handler(
            &mut handler,
            &mut runtime,
            &request,
            &device_handler_test_principal(),
        );
        assert!(matches!(
            response.outcome,
            BacnetServerRpcOutcome::Ack { .. }
        ));
        assert_eq!(
            *order.lock().unwrap(),
            vec![
                "export_license",
                "password",
                "reinitialize_allowed",
                "operation_authorization"
            ]
        );
    }

    #[test]
    fn niagara_wrong_device_handler_password_maps_to_security_error() {
        let commits = Arc::new(Mutex::new(Vec::new()));
        let committed = Arc::clone(&commits);
        let mut handler = DeviceHandlerRuntime {
            state: BacnetDeviceHandlerState::new(13),
            authorize: Box::new(|_, _| Ok(())),
            verify_password: Box::new(|_, _| Err("invalid BACnet password".to_owned())),
            commit: Box::new(move |state, event, intent| {
                committed
                    .lock()
                    .unwrap()
                    .push((state.clone(), event.clone(), intent.clone()));
                Ok(())
            }),
            clock: Box::new(|| Ok(1_000)),
            warm_restart_supported: false,
        };
        let mut runtime = StationRuntime::new("station-a", 13).unwrap();
        runtime.start().unwrap();
        let request = device_handler_test_request(
            BacnetServerRpcService::DeviceCommunicationControl,
            serde_json::json!({
                "mode": "disable",
                "duration_minutes": 5,
                "password": "wrong"
            }),
        );

        let response = dispatch_device_handler(
            &mut handler,
            &mut runtime,
            &request,
            &device_handler_test_principal(),
        );
        assert_eq!(
            response.outcome,
            BacnetServerRpcOutcome::Error {
                error_class: 4,
                error_code: 26,
            }
        );
        let commits = commits.lock().unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].1.outcome, "denied");
        assert!(commits[0].1.reason.contains("invalid BACnet password"));
    }

    #[test]
    fn device_handler_does_not_ack_when_durable_transition_commit_fails() {
        let mut handler = DeviceHandlerRuntime {
            state: BacnetDeviceHandlerState::new(13),
            authorize: Box::new(|_, _| Ok(())),
            verify_password: Box::new(|_, _| Ok(())),
            commit: Box::new(|_, _, _| Err("durable Station commit failed".to_owned())),
            clock: Box::new(|| Ok(1_000)),
            warm_restart_supported: false,
        };
        let mut runtime = StationRuntime::new("station-a", 13).unwrap();
        runtime.start().unwrap();
        let request = device_handler_test_request(
            BacnetServerRpcService::DeviceCommunicationControl,
            serde_json::json!({
                "mode": "disable",
                "duration_minutes": 0
            }),
        );

        let response = dispatch_device_handler(
            &mut handler,
            &mut runtime,
            &request,
            &device_handler_test_principal(),
        );

        assert_eq!(
            response.outcome,
            BacnetServerRpcOutcome::Abort { reason: 0 }
        );
        assert_eq!(
            handler.state.communication,
            avic_engineering_core::bacnet_server_device::BacnetDeviceCommunicationState::Enabled
        );
        assert!(runtime
            .bacnet_device_communication_state()
            .permits_initiation());
    }

    #[test]
    fn reinitialize_backup_is_a_durable_outbox_intent_not_a_fake_ack() {
        use std::sync::{Arc, Mutex};

        let intents = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&intents);
        let mut handler = DeviceHandlerRuntime {
            state: BacnetDeviceHandlerState::new(13),
            authorize: Box::new(|_, _| Ok(())),
            verify_password: Box::new(|_, _| Ok(())),
            commit: Box::new(move |_, event, intent| {
                assert_eq!(event.operation, "device_backup_start");
                recorded.lock().unwrap().push(intent);
                Ok(())
            }),
            clock: Box::new(|| Ok(1_000)),
            warm_restart_supported: false,
        };
        let mut runtime = StationRuntime::new("station-a", 13).unwrap();
        runtime.start().unwrap();
        let request = device_handler_test_request(
            BacnetServerRpcService::ReinitializeDevice,
            serde_json::json!({ "operation": "start_backup" }),
        );

        let response = dispatch_device_handler(
            &mut handler,
            &mut runtime,
            &request,
            &device_handler_test_principal(),
        );

        assert!(matches!(
            response.outcome,
            BacnetServerRpcOutcome::Ack { .. }
        ));
        assert!(matches!(
            handler.state.backup_restore,
            avic_engineering_core::bacnet_server_device::BacnetBackupRestorePhase::BackupStarted { .. }
        ));
        assert_eq!(
            intents.lock().unwrap().as_slice(),
            &[Some(BacnetDeviceIntent::BeginBackup)]
        );
    }
}

#[cfg(test)]
mod bacnet_server_host_batch_result_tests {
    use super::*;

    #[test]
    fn write_property_failure_never_qualifies_for_ack() {
        let results = vec![Err("owning_worker_write_failed".to_owned())];
        assert!(!bacnet_server_host_batch_can_settle(
            &BacnetServerRpcService::WriteProperty,
            &results,
        ));
    }

    #[test]
    fn wpm_successful_prefix_and_final_failure_reach_indexed_error_completion() {
        // Preserve the ordered Host results so complete_pending can commit
        // the confirmed prefix and return WritePropertyMultipleError.
        let results = vec![
            Ok(serde_json::json!({"readback": 21.5})),
            Err("owning_worker_write_failed".to_owned()),
        ];
        assert!(bacnet_server_host_batch_can_settle(
            &BacnetServerRpcService::WritePropertyMultiple,
            &results,
        ));
    }

    #[test]
    fn wpm_single_item_failure_is_a_valid_indexed_error_completion() {
        let results = vec![Err("owning_worker_write_failed".to_owned())];
        assert!(bacnet_server_host_batch_can_settle(
            &BacnetServerRpcService::WritePropertyMultiple,
            &results,
        ));
    }

    #[test]
    fn wpm_multiple_failures_are_rejected_as_invalid_host_result_order() {
        let results = vec![
            Ok(serde_json::json!({"readback": 21.5})),
            Err("first_failure".to_owned()),
            Err("unexpected_second_failure".to_owned()),
        ];
        assert!(!bacnet_server_host_batch_can_settle(
            &BacnetServerRpcService::WritePropertyMultiple,
            &results,
        ));
    }

    #[test]
    fn wpm_failure_before_last_executed_item_is_rejected() {
        let results = vec![
            Err("owning_worker_write_failed".to_owned()),
            Ok(serde_json::json!({"readback": 21.5})),
        ];
        assert!(!bacnet_server_host_batch_can_settle(
            &BacnetServerRpcService::WritePropertyMultiple,
            &results,
        ));
    }

    #[test]
    fn complete_success_is_settleable_and_empty_batch_is_not() {
        let results = vec![
            Ok(serde_json::json!({"accepted": true})),
            Ok(serde_json::json!({"readback": 21.5})),
        ];
        assert!(bacnet_server_host_batch_can_settle(
            &BacnetServerRpcService::WritePropertyMultiple,
            &results,
        ));
        assert!(!bacnet_server_host_batch_can_settle(
            &BacnetServerRpcService::WritePropertyMultiple,
            &[],
        ));
    }
}

#[cfg(test)]
mod host_write_readback_tests {
    use super::*;
    use avic_engineering_core::bacnet_server_contract::{
        BacnetExportObject, BacnetExportObjectType, BacnetPointBinding, BacnetPriority,
        BacnetSegmentationSupport, BacnetServerAuxObjectTable, BacnetServerExportFolderTable,
        BacnetServerFileDescriptorTable,
    };

    fn test_device() -> BacnetServerDevice {
        let mut device = BacnetServerDevice {
            device_instance: 1234,
            object_name: "AVIC-Station".to_owned(),
            vendor_identifier: 999,
            vendor_name: "AVIC".to_owned(),
            model_name: "AVIC Core".to_owned(),
            firmware_revision: "1".to_owned(),
            application_software_version: "1".to_owned(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: BacnetSegmentationSupport::Both,
            export_table: Default::default(),
            auxiliary_objects: BacnetServerAuxObjectTable::default(),
            export_folders: BacnetServerExportFolderTable::default(),
            file_descriptors: BacnetServerFileDescriptorTable::default(),
            notification_classes:
                avic_engineering_core::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments:
                avic_engineering_core::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: avic_engineering_core::bacnet_server_calendar::BacnetCalendarTable::default(
            ),
            schedule_exports:
                avic_engineering_core::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports:
                avic_engineering_core::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        let mut object = BacnetExportObject::new(
            BacnetObjectId {
                object_type: 1,
                instance: 17,
            },
            BacnetExportObjectType::AnalogOutput,
            "AHU-SupplyTemp".to_owned(),
            BacnetPointBinding {
                station_id: "station-1".to_owned(),
                point_id: "ahu.supply.temp".to_owned(),
                generation: 9,
            },
            BacnetServerValue::Real(18.0),
        )
        .unwrap();
        object
            .write_present_value(BacnetServerValue::Real(10.0), BacnetPriority(4))
            .unwrap();
        object
            .write_present_value(BacnetServerValue::Real(21.5), BacnetPriority(8))
            .unwrap();
        device.export_table.insert(object).unwrap();
        device.validate().unwrap();
        device
    }

    fn test_event() -> BacnetWriteAuditEvent {
        BacnetWriteAuditEvent {
            principal_id: "engineer".to_owned(),
            station_id: "station-1".to_owned(),
            station_generation: 9,
            lease_epoch: 3,
            object: BacnetObjectId {
                object_type: 1,
                instance: 17,
            },
            point_id: "ahu.supply.temp".to_owned(),
            property_id: 85,
            priority: BacnetPriority(8),
            requested_value: BacnetServerValue::Real(21.5),
            previous_value: BacnetServerValue::Real(10.0),
            resulting_value: BacnetServerValue::Real(10.0),
            resulting_revision: 2,
        }
    }

    fn worker_result(
        command_id: &str,
        priority: u64,
        priority_slot: Value,
        readback: Value,
    ) -> Value {
        serde_json::json!({
            "worker_id": "bacnet-worker",
            "runtime_generation": 9,
            "result": {
                "command_id": command_id,
                "reservation_sequence": 10,
                "readback_sequence": 11,
                "readback_observed_at_ns": 12,
                "device_instance": 1234,
                "object_type": 1,
                "object_instance": 17,
                "property_id": 85,
                "priority": priority,
                "acknowledged": true,
                "priority_slot": priority_slot,
                "readback": readback,
                "telemetry_delivery": "ingress_admitted"
            }
        })
    }

    #[test]
    fn omitted_server_write_priority_uses_proxy_default_for_physical_command() {
        assert_eq!(effective_bacnet_proxy_write_priority(None, 8), Some(8));
        assert_eq!(effective_bacnet_proxy_write_priority(Some(5), 8), Some(5));
        assert_eq!(effective_bacnet_proxy_write_priority(None, 0), None);
        assert_eq!(effective_bacnet_proxy_write_priority(Some(17), 8), None);
    }

    #[test]
    fn host_readback_reconciles_priority_handoff_and_advances_cov_revision() {
        let mut candidate = test_device();
        let mut events = vec![test_event()];
        let host_result = worker_result(
            "bwp-0123456789abcdef0123456789abcdef",
            8,
            serde_json::json!({"value_type": "real", "value": 21.5}),
            serde_json::json!({"value_type": "real", "value": 10.0}),
        );
        let mut host_result = host_result;
        host_result["relinquished_priority"] = serde_json::json!(4);
        host_result["relinquish_result"] = worker_result(
            "bwp-relinquish-0123456789abcdef",
            4,
            serde_json::json!({"value_type": "null", "value": null}),
            serde_json::json!({"value_type": "real", "value": 21.5}),
        );

        apply_host_bacnet_write_readback(
            &mut candidate,
            &mut events,
            "bwp-0123456789abcdef0123456789abcdef",
            (1234, 1, 17, 85),
            8,
            &host_result,
        )
        .unwrap();

        let object = candidate
            .export_table
            .get(BacnetObjectId {
                object_type: 1,
                instance: 17,
            })
            .unwrap();
        // Relinquishing physical ProxyExt priority 4 must not erase the
        // independently owned exported Server object's priority-4 slot.
        assert_eq!(object.priority_array[3], BacnetServerValue::Real(10.0));
        assert_eq!(object.priority_array[7], BacnetServerValue::Real(21.5));
        assert_eq!(object.present_value, BacnetServerValue::Real(21.5));
        assert_eq!(object.value_revision, 3);
        assert_eq!(events[0].resulting_value, BacnetServerValue::Real(21.5));
        assert_eq!(events[0].resulting_revision, 3);
    }

    #[test]
    fn host_readback_rejects_relinquish_without_fresh_independent_readback() {
        let mut candidate = test_device();
        let before_candidate = candidate.clone();
        let mut events = vec![test_event()];
        let before_events = events.clone();
        let mut host_result = worker_result(
            "bwp-0123456789abcdef0123456789abcdef",
            8,
            serde_json::json!({"value_type": "real", "value": 21.5}),
            serde_json::json!({"value_type": "real", "value": 10.0}),
        );
        host_result["relinquished_priority"] = serde_json::json!(4);
        host_result["relinquish_result"] = worker_result(
            "bwp-relinquish-0123456789abcdef",
            4,
            serde_json::json!({"value_type": "null", "value": null}),
            serde_json::json!({"value_type": "real", "value": 21.5}),
        );
        // A transport ACK without a new independent readback is not proof
        // that the previous physical Priority_Array slot became NULL.
        host_result["relinquish_result"]["result"]["readback_sequence"] = serde_json::json!(0);

        assert!(apply_host_bacnet_write_readback(
            &mut candidate,
            &mut events,
            "bwp-0123456789abcdef0123456789abcdef",
            (1234, 1, 17, 85),
            8,
            &host_result,
        )
        .is_err());
        assert_eq!(candidate, before_candidate);
        assert_eq!(events, before_events);
    }

    #[test]
    fn stale_station_generation_rejects_host_completion_before_durable_commit() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut runtime = StationRuntime::new("station-1", 10).unwrap();
        runtime.start().unwrap();

        let request = BacnetServerRpcRequest {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: "stale-host-write".to_owned(),
            invoke_id: 7,
            transport: crate::bacnet_server_rpc::BacnetServerRpcTransport::BacnetIp,
            source: "192.0.2.10".to_owned(),
            source_port: 47808,
            station_generation: 9,
            worker_epoch: 3,
            deadline_budget_ms: 1000,
            service: BacnetServerRpcService::WriteProperty,
            decoded_request: serde_json::json!({
                "object": {"object_type": 1, "instance": 17},
                "property_id": 85,
                "value": {"kind": "real", "value": 21.5},
                "priority": 8
            }),
        };
        let principal = BacnetWritePrincipal {
            principal_id: "engineer".to_owned(),
            station_id: "station-1".to_owned(),
            expected_station_generation: 9,
            lease_epoch: 3,
        };
        let commits = Arc::new(AtomicUsize::new(0));
        let commit_counter = Arc::clone(&commits);
        let mut dispatcher = BacnetServerRuntimeDispatcher::new(
            test_device(),
            |_request, _binding| Err("unused".to_owned()),
            |_principal, _request| Ok(()),
            |_authorization| Ok(()),
            |_device, _events| Ok(()),
        );
        dispatcher.durable_point_write_commit = Some(Box::new(
            move |_command_id, _request, _principal, candidate, _events| {
                commit_counter.fetch_add(1, Ordering::SeqCst);
                Ok(candidate.clone())
            },
        ));
        dispatcher.pending_point_writes.insert(
            request.rpc_id.clone(),
            PendingPointWriteCommit {
                command_id: "bwp-stale-generation".to_owned(),
                item_command_ids: vec!["bwp-stale-generation-00".to_owned()],
                host_targets: vec![(1234, 1, 17, 85)],
                host_priorities: vec![8],
                request: request.clone(),
                principal,
                original_device: test_device(),
                candidate: test_device(),
                events: vec![test_event()],
            },
        );
        let response = BacnetServerRpcResponse {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome: BacnetServerRpcOutcome::Ack {
                encoded_value: serde_json::json!({"host_results": [{"ok": {"result": {}}}]}),
            },
        };

        let completed = dispatcher.complete_pending(&mut runtime, &request, response);

        assert!(matches!(
            completed.outcome,
            BacnetServerRpcOutcome::Abort { .. }
        ));
        assert_eq!(commits.load(Ordering::SeqCst), 0);
        assert!(!dispatcher
            .pending_point_writes
            .contains_key(&request.rpc_id));
    }

    #[test]
    fn omitted_priority_keeps_server_slot_16_separate_from_proxy_priority() {
        let mut candidate = test_device();
        let mut event = test_event();
        event.object = BacnetObjectId {
            object_type: 1,
            instance: 18,
        };
        let mut exported = BacnetExportObject::new(
            event.object,
            BacnetExportObjectType::AnalogOutput,
            "Exported-Point".to_owned(),
            BacnetPointBinding {
                station_id: "station-1".to_owned(),
                point_id: "ahu.supply.temp".to_owned(),
                generation: 9,
            },
            BacnetServerValue::Real(18.0),
        )
        .unwrap();
        // Keep the exported Server Priority_Array independent from the
        // physical ProxyExt priority selected by the Host write.
        exported
            .write_present_value(BacnetServerValue::Real(10.0), BacnetPriority(4))
            .unwrap();
        exported
            .write_present_value(BacnetServerValue::Real(21.5), BacnetPriority(8))
            .unwrap();
        candidate.export_table.insert(exported).unwrap();
        event.priority = BacnetPriority(16);
        // The exported Server slot stores the APDU value at priority 16;
        // the Station ProxyExt independently routes the physical write at 8.
        event.requested_value = BacnetServerValue::Real(27.0);
        let mut events = vec![event];
        let mut host_result = worker_result(
            "bwp-0123456789abcdef0123456789abcdef",
            8,
            serde_json::json!({"value_type": "real", "value": 27.0}),
            serde_json::json!({"value_type": "real", "value": 10.0}),
        );
        host_result["relinquished_priority"] = serde_json::json!(4);
        host_result["relinquish_result"] = worker_result(
            "bwp-relinquish-0123456789abcdef",
            4,
            serde_json::json!({"value_type": "null", "value": null}),
            serde_json::json!({"value_type": "real", "value": 27.0}),
        );

        apply_host_bacnet_write_readback(
            &mut candidate,
            &mut events,
            "bwp-0123456789abcdef0123456789abcdef",
            (1234, 1, 17, 85),
            8,
            &host_result,
        )
        .unwrap();

        let object = candidate
            .export_table
            .get(BacnetObjectId {
                object_type: 1,
                instance: 18,
            })
            .unwrap();
        assert_eq!(object.priority_array[3], BacnetServerValue::Real(10.0));
        assert_eq!(object.priority_array[7], BacnetServerValue::Real(21.5));
        assert_eq!(object.priority_array[15], BacnetServerValue::Real(27.0));
    }

    #[test]
    fn host_readback_preserves_higher_priority_present_value_without_false_revision() {
        let mut candidate = test_device();
        let mut events = vec![test_event()];
        let host_result = worker_result(
            "bwp-0123456789abcdef0123456789abcdef",
            8,
            serde_json::json!({"value_type": "real", "value": 21.5}),
            serde_json::json!({"value_type": "real", "value": 10.0}),
        );

        apply_host_bacnet_write_readback(
            &mut candidate,
            &mut events,
            "bwp-0123456789abcdef0123456789abcdef",
            (1234, 1, 17, 85),
            8,
            &host_result,
        )
        .unwrap();

        let object = candidate
            .export_table
            .get(BacnetObjectId {
                object_type: 1,
                instance: 17,
            })
            .unwrap();
        assert_eq!(object.priority_array[3], BacnetServerValue::Real(10.0));
        assert_eq!(object.priority_array[7], BacnetServerValue::Real(21.5));
        assert_eq!(object.present_value, BacnetServerValue::Real(10.0));
        assert_eq!(object.value_revision, 2);
        assert_eq!(events[0].resulting_value, BacnetServerValue::Real(10.0));
        assert_eq!(events[0].resulting_revision, 2);
    }

    #[test]
    fn host_readback_rejects_physical_proxy_target_mismatch_without_mutating_candidate() {
        let mut candidate = test_device();
        let before = candidate.clone();
        let mut events = vec![test_event()];
        let mut host_result = worker_result(
            "bwp-0123456789abcdef0123456789abcdef",
            8,
            serde_json::json!({"value_type": "real", "value": 21.5}),
            serde_json::json!({"value_type": "real", "value": 10.0}),
        );
        host_result["result"]["object_instance"] = serde_json::json!(18);

        assert!(apply_host_bacnet_write_readback(
            &mut candidate,
            &mut events,
            "bwp-0123456789abcdef0123456789abcdef",
            (1234, 1, 17, 85),
            8,
            &host_result,
        )
        .is_err());
        assert_eq!(candidate, before);
    }

    #[test]
    fn station_point_publications_update_server_export_and_queue_cov() {
        let mut runtime = StationRuntime::new("station-1", 9).unwrap();
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.10".to_owned(),
            port: 47_808,
            process_id: 55,
        };
        runtime
            .subscribe_bacnet_cov(
                BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: BacnetObjectId {
                        object_type: 1,
                        instance: 17,
                    },
                    monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                    confirmed_notifications: true,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                100,
            )
            .unwrap();

        let mut dispatcher = BacnetServerRuntimeDispatcher::new(
            test_device(),
            |_request, _binding| Err("unused".to_owned()),
            |_principal, _request| Ok(()),
            |_request| Ok(()),
            |_device, _events| Ok(()),
        );
        // Initialize the dispatcher cursor against the recovered Station WAL
        // before accepting live telemetry; history must not be replayed as new COV.
        dispatcher.tick_with_clock(&mut runtime, 100);
        let make_point = |sequence| crate::station_runtime::PointValue {
            value: serde_json::json!(23.5),
            quality: crate::station_runtime::PointQuality::Good,
            source_timestamp_ns: Some(10_000_000 + sequence),
            receive_timestamp_ns: 10_000_001 + sequence,
            server_timestamp_ns: 10_000_002 + sequence,
            source_id: "worker-bacnet".to_owned(),
            generation: 9,
            sequence,
            status_flags: 0,
            schema_version: crate::station_runtime::POINT_VALUE_SCHEMA_VERSION,
        };
        runtime
            .publish_point("ahu.supply.temp", make_point(3))
            .unwrap();

        dispatcher.tick_with_clock(&mut runtime, 101);
        let lease = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 102, 50)
            .unwrap()
            .expect("Station Point change must create a server COV delivery");
        assert_eq!(lease.candidate.value, BacnetServerValue::Real(23.5));
        let exported = dispatcher
            .device()
            .export_table
            .get(BacnetObjectId {
                object_type: 1,
                instance: 17,
            })
            .unwrap();
        assert_eq!(exported.present_value, BacnetServerValue::Real(23.5));
        assert_eq!(exported.value_revision, 3);

        runtime
            .complete_bacnet_cov_delivery(lease.delivery_id, 103)
            .unwrap();
        runtime
            .publish_point("ahu.supply.temp", make_point(4))
            .unwrap();
        dispatcher.tick_with_clock(&mut runtime, 104);
        assert!(
            runtime
                .claim_next_bacnet_cov_delivery(&subscriber, 105, 50)
                .unwrap()
                .is_none(),
            "an unchanged Station value must not emit another COV"
        );
    }

    #[test]
    fn quality_recovery_emits_initial_cov_when_present_value_is_unchanged() {
        let mut runtime = StationRuntime::new("station-1", 9).unwrap();
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.12".to_owned(),
            port: 47_808,
            process_id: 57,
        };
        let make_point = |quality, sequence| crate::station_runtime::PointValue {
            value: serde_json::json!(21.5),
            quality,
            source_timestamp_ns: Some(30_000_000 + sequence),
            receive_timestamp_ns: 30_000_001 + sequence,
            server_timestamp_ns: 30_000_002 + sequence,
            source_id: "worker-bacnet".to_owned(),
            generation: 9,
            sequence,
            status_flags: 0,
            schema_version: crate::station_runtime::POINT_VALUE_SCHEMA_VERSION,
        };
        runtime
            .publish_point(
                "ahu.supply.temp",
                make_point(crate::station_runtime::PointQuality::Bad, 1),
            )
            .unwrap();
        runtime.set_test_point_receive_monotonic_ns("ahu.supply.temp", 200);
        runtime
            .subscribe_bacnet_cov(
                BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: BacnetObjectId {
                        object_type: 1,
                        instance: 17,
                    },
                    monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                    confirmed_notifications: true,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                200,
            )
            .unwrap();

        let mut dispatcher = BacnetServerRuntimeDispatcher::new(
            test_device(),
            |_request, _binding| Err("unused".to_owned()),
            |_principal, _request| Ok(()),
            |_request| Ok(()),
            |_device, _events| Ok(()),
        );
        dispatcher.tick_with_clock(&mut runtime, 200);
        assert!(runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 201, 50)
            .unwrap()
            .is_none());

        runtime
            .publish_point(
                "ahu.supply.temp",
                make_point(crate::station_runtime::PointQuality::Good, 2),
            )
            .unwrap();
        runtime.set_test_point_receive_monotonic_ns("ahu.supply.temp", 202);
        dispatcher.tick_with_clock(&mut runtime, 202);

        let lease = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 203, 50)
            .unwrap()
            .expect(
                "quality recovery must seed the new subscription even at unchanged Present_Value",
            );
        assert_eq!(lease.candidate.value, BacnetServerValue::Real(21.5));
        assert_eq!(lease.candidate.source_revision, 2);
        assert_eq!(
            dispatcher
                .device()
                .export_table
                .get(BacnetObjectId {
                    object_type: 1,
                    instance: 17,
                })
                .unwrap()
                .present_value,
            BacnetServerValue::Real(21.5)
        );
    }

    #[test]
    fn dispatcher_restart_reconciles_one_fresh_point_without_replaying_wal_history() {
        let mut runtime = StationRuntime::new("station-1", 9).unwrap();
        runtime.start().unwrap();
        let subscriber = BacnetCovSubscriber {
            address: "192.0.2.11".to_owned(),
            port: 47_808,
            process_id: 56,
        };
        let point = crate::station_runtime::PointValue {
            value: serde_json::json!(24.0),
            quality: crate::station_runtime::PointQuality::Good,
            source_timestamp_ns: Some(20_000_000),
            receive_timestamp_ns: 20_000_001,
            server_timestamp_ns: 20_000_002,
            source_id: "worker-bacnet".to_owned(),
            generation: 9,
            sequence: 7,
            status_flags: 0,
            schema_version: crate::station_runtime::POINT_VALUE_SCHEMA_VERSION,
        };
        runtime.publish_point("ahu.supply.temp", point).unwrap();
        runtime.set_test_point_receive_monotonic_ns("ahu.supply.temp", 200);
        runtime
            .subscribe_bacnet_cov(
                BacnetCovSubscribeRequest {
                    subscriber: subscriber.clone(),
                    monitored_object: BacnetObjectId {
                        object_type: 1,
                        instance: 17,
                    },
                    monitored_property: BacnetCovPropertyReference::PRESENT_VALUE,
                    confirmed_notifications: true,
                    lifetime_seconds: 120,
                    cov_increment: None,
                },
                200,
            )
            .unwrap();

        let mut dispatcher = BacnetServerRuntimeDispatcher::new(
            test_device(),
            |_request, _binding| Err("unused".to_owned()),
            |_principal, _request| Ok(()),
            |_request| Ok(()),
            |_device, _events| Ok(()),
        );
        dispatcher.tick_with_clock(&mut runtime, 201);
        let lease = runtime
            .claim_next_bacnet_cov_delivery(&subscriber, 202, 50)
            .unwrap()
            .expect("fresh current Station Point must seed the COV publisher");
        assert_eq!(lease.candidate.value, BacnetServerValue::Real(24.0));
        assert_eq!(lease.candidate.source_revision, 7);
        assert_eq!(
            dispatcher
                .device()
                .export_table
                .get(BacnetObjectId {
                    object_type: 1,
                    instance: 17,
                })
                .unwrap()
                .present_value,
            BacnetServerValue::Real(24.0)
        );
    }

    #[test]
    fn host_readback_rejects_priority_slot_mismatch_without_mutating_candidate() {
        let mut candidate = test_device();
        let before = candidate.clone();
        let mut events = vec![test_event()];
        let host_result = worker_result(
            "bwp-0123456789abcdef0123456789abcdef",
            8,
            serde_json::json!({"value_type": "real", "value": 99.0}),
            serde_json::json!({"value_type": "real", "value": 99.0}),
        );

        assert!(apply_host_bacnet_write_readback(
            &mut candidate,
            &mut events,
            "bwp-0123456789abcdef0123456789abcdef",
            (1234, 1, 17, 85),
            8,
            &host_result,
        )
        .is_err());
        assert_eq!(candidate, before);
    }
}
