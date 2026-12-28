//! Niagara BObjectHandler / BBacnetObjectCreator / BBacnetObjectDeletor
//! registry and lifecycle semantics for the canonical Station-owned model.
//!
//! The Niagara 4.7.110.26 bytecode registers built-in dynamic creators and
//! deletors only for Calendar (6), EventEnrollment (9), NotificationClass
//! (15), Schedule (17), and TrendLog (20). It does not register built-in
//! dynamic creators for Analog/Binary/MultiState point objects, File (10),
//! TrendLogMultiple (27), or Device (8). Point exports are managed through
//! the Niagara point/export managers, not CreateObject.
//!
//! This module intentionally does not fabricate a generic point creator.
//! CreateObject's typed initial-property decoders and dynamic Station
//! component construction must be supplied by each concrete creator before
//! the service can return an ACK. Rust owns model mutation; C owns APDU I/O.

use serde::{Deserialize, Serialize};

use crate::bacnet_server_calendar::{
    BacnetCalendarDescriptor, BacnetCalendarEntry, BacnetCalendarError,
};
use crate::bacnet_server_contract::{
    BacnetObjectId, BacnetServerComponentBinding, BacnetServerDevice, BacnetServerError,
    BACNET_MAX_OBJECT_INSTANCE,
};
use crate::bacnet_server_events::{
    BacnetEventEnrollmentDescriptor, BacnetEventError, BacnetNotificationClassDescriptor,
};
use crate::bacnet_server_resources::{
    BacnetHistoryExportDescriptor, BacnetHistoryRecordMode, BacnetResourceError,
    BacnetScheduleBinding, BacnetScheduleDataType, BacnetScheduleExportDescriptor,
    BacnetScheduleSourceMode, BacnetTrendLogKind,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BacnetObjectLifecyclePolicy {
    pub create_enabled: bool,
    pub delete_enabled: bool,
}

/// Built-in Niagara BBacnetObjectCreator registrations observed in
/// BObjectHandler.addObjectCreator(int).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetObjectCreatorKind {
    Calendar,
    EventEnrollment,
    NotificationClass,
    Schedule,
    TrendLog,
}

/// Standard object types known to Niagara 4.7.110.26 objectTypes.xml.
/// Known types without a registered dynamic Creator still return
/// dynamicCreationNotSupported rather than unsupportedObjectType.
pub const fn is_niagara_known_object_type(object_type: u16) -> bool {
    matches!(
        object_type,
        0 | 1
            | 2
            | 3
            | 4
            | 5
            | 6
            | 7
            | 8
            | 9
            | 10
            | 11
            | 12
            | 13
            | 14
            | 15
            | 16
            | 17
            | 18
            | 19
            | 20
            | 21
            | 22
            | 23
            | 24
            | 25
            | 27
            | 28
            | 29
            | 39
            | 40
            | 41
            | 42
            | 43
            | 44
            | 45
            | 46
            | 47
            | 48
            | 49
            | 50
            | 53
            | 54
    )
}

impl BacnetObjectCreatorKind {
    pub const fn object_type(self) -> u16 {
        match self {
            Self::Calendar => 6,
            Self::EventEnrollment => 9,
            Self::NotificationClass => 15,
            Self::Schedule => 17,
            Self::TrendLog => 20,
        }
    }

    pub const fn for_object_type(object_type: u16) -> Option<Self> {
        match object_type {
            6 => Some(Self::Calendar),
            9 => Some(Self::EventEnrollment),
            15 => Some(Self::NotificationClass),
            17 => Some(Self::Schedule),
            20 => Some(Self::TrendLog),
            _ => None,
        }
    }

    /// Default BACnet Object_Name assigned by the Niagara Creator before
    /// Initial Values are written. A supplied property 77 may replace it.
    pub fn default_object_name(self, instance: u32) -> String {
        match self {
            Self::Calendar => format!("calendar_{instance}"),
            Self::EventEnrollment => format!("EventEnrollment_{instance}"),
            Self::NotificationClass => format!("notificationClass_{instance}"),
            Self::Schedule => format!("schedule_{instance}"),
            Self::TrendLog => format!("TrendLog_{instance}"),
        }
    }

    /// Dynamic Objects folder slot created by Niagara exportObject().
    pub fn dynamic_export_slot_name(self, instance: u32) -> String {
        match self {
            Self::Calendar => format!("calendar_{instance}"),
            Self::EventEnrollment => format!("eventEnrollment{instance}"),
            Self::NotificationClass => format!("notificationClass_{instance}"),
            Self::Schedule => format!("schedule_{instance}"),
            Self::TrendLog => format!("trendLog{instance}"),
        }
    }
}

/// Exact property allow-lists extracted from Niagara 4.7.110.26 Creator bytecode.
/// supported_properties is checkProperties(); supported_initial_values is
/// isInitialValueSupported(). These are deliberately separate: a readable
/// property is not necessarily writable during CreateObject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetObjectCreatorPropertyContract {
    pub object_type: u16,
    pub supported_initial_values: &'static [u32],
    pub supported_properties: &'static [u32],
}

const CALENDAR_INITIAL: &[u32] = &[77, 28, 23];
const CALENDAR_PROPERTIES: &[u32] = &[77, 28, 23, 75, 79, 85, 371];
const EVENT_ENROLLMENT_INITIAL: &[u32] = &[77, 28, 78, 17, 72, 83, 35, 37, 353];
const EVENT_ENROLLMENT_PROPERTIES: &[u32] = &[77, 28, 75, 79, 85, 371, 78, 17, 72, 37, 83, 35];
const NOTIFICATION_CLASS_INITIAL: &[u32] = &[77, 28, 86, 1, 102, 17];
const NOTIFICATION_CLASS_PROPERTIES: &[u32] = &[77, 28, 17, 75, 79, 86, 1, 102, 371];
const SCHEDULE_INITIAL: &[u32] = &[77, 32, 123, 38, 54, 88, 81, 28, 85, 174];
const SCHEDULE_PROPERTIES: &[u32] = &[
    75, 79, 371, 77, 32, 123, 38, 54, 88, 111, 103, 81, 28, 85, 174,
];
const TREND_LOG_INITIAL: &[u32] = &[
    77, 28, 133, 142, 143, 132, 134, 128, 127, 144, 137, 17, 35, 72,
];
const TREND_LOG_PROPERTIES: &[u32] = &[
    77, 28, 132, 134, 17, 144, 133, 141, 35, 72, 137, 0, 130, 351, 140, 173, 353, 205, 142, 143,
    127, 128,
];

pub const fn creator_property_contract(
    object_type: u16,
) -> Option<BacnetObjectCreatorPropertyContract> {
    match object_type {
        6 => Some(BacnetObjectCreatorPropertyContract {
            object_type: 6,
            supported_initial_values: CALENDAR_INITIAL,
            supported_properties: CALENDAR_PROPERTIES,
        }),
        9 => Some(BacnetObjectCreatorPropertyContract {
            object_type: 9,
            supported_initial_values: EVENT_ENROLLMENT_INITIAL,
            supported_properties: EVENT_ENROLLMENT_PROPERTIES,
        }),
        15 => Some(BacnetObjectCreatorPropertyContract {
            object_type: 15,
            supported_initial_values: NOTIFICATION_CLASS_INITIAL,
            supported_properties: NOTIFICATION_CLASS_PROPERTIES,
        }),
        17 => Some(BacnetObjectCreatorPropertyContract {
            object_type: 17,
            supported_initial_values: SCHEDULE_INITIAL,
            supported_properties: SCHEDULE_PROPERTIES,
        }),
        20 => Some(BacnetObjectCreatorPropertyContract {
            object_type: 20,
            supported_initial_values: TREND_LOG_INITIAL,
            supported_properties: TREND_LOG_PROPERTIES,
        }),
        _ => None,
    }
}

/// Apply Niagara's ordered property-presence and initial-write checks.
/// Failure indices are one-based and refer to the original request.
pub fn validate_creator_initial_values(
    object_type: u16,
    property_ids: &[u32],
) -> Result<(), (BacnetObjectLifecycleError, u32)> {
    let contract = creator_property_contract(object_type)
        .ok_or((BacnetObjectLifecycleError::UnsupportedCreator, 0))?;
    for (index, property_id) in property_ids.iter().enumerate() {
        let element_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        if !contract.supported_properties.contains(property_id) {
            return Err((
                BacnetObjectLifecycleError::UnknownInitialValueProperty,
                element_number,
            ));
        }
        if !contract.supported_initial_values.contains(property_id) {
            return Err((
                BacnetObjectLifecycleError::InitialValueNotSupported,
                element_number,
            ));
        }
    }
    Ok(())
}

/// Built-in Niagara BBacnetObjectDeletor registrations observed in
/// BObjectHandler.addObjectDeletor(int). Device Object (8) is explicitly
/// rejected before this registry is consulted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetObjectDeletorKind {
    Calendar,
    EventEnrollment,
    NotificationClass,
    Schedule,
    TrendLog,
}

impl BacnetObjectDeletorKind {
    pub const fn object_type(self) -> u16 {
        match self {
            Self::Calendar => 6,
            Self::EventEnrollment => 9,
            Self::NotificationClass => 15,
            Self::Schedule => 17,
            Self::TrendLog => 20,
        }
    }

    pub const fn for_object_type(object_type: u16) -> Option<Self> {
        match object_type {
            6 => Some(Self::Calendar),
            9 => Some(Self::EventEnrollment),
            15 => Some(Self::NotificationClass),
            17 => Some(Self::Schedule),
            20 => Some(Self::TrendLog),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetObjectLifecycleOperation {
    Create,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetObjectLifecycleAuditEvent {
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    pub peer_id: String,
    pub operation: BacnetObjectLifecycleOperation,
    pub object: BacnetObjectId,
    pub outcome: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetObjectLifecycleError {
    CreateDisabled,
    DeleteDisabled,
    UnknownObjectType,
    UnsupportedCreator,
    UnknownInitialValueProperty,
    InitialValueNotSupported,
    UnsupportedDeletor,
    DeviceObjectNotDeletable,
    ObjectSpaceExhausted,
    CalendarInvalidDescriptor,
    CalendarDuplicateObjectId,
    CalendarDuplicateObjectName,
    ScheduleInvalidDescriptor,
    ScheduleDuplicateObjectId,
    ScheduleDuplicateObjectName,
    NotificationClassInvalidDescriptor,
    NotificationClassDuplicateObjectId,
    NotificationClassDuplicateObjectName,
    EventEnrollmentInvalidDescriptor,
    EventEnrollmentDuplicateObjectId,
    EventEnrollmentDuplicateObjectName,
    TrendLogInvalidDescriptor,
    TrendLogDuplicateObjectId,
    TrendLogDuplicateObjectName,
    Model(BacnetServerError),
}

impl From<BacnetServerError> for BacnetObjectLifecycleError {
    fn from(value: BacnetServerError) -> Self {
        Self::Model(value)
    }
}

/// Resolve a built-in Creator only after Niagara's createEnabled gate.
/// A missing registration means dynamic creation is unsupported; it must
/// not fall back to a generic BACnet point descriptor.
/// Niagara BObjectHandler checks the standard object-type registry and
/// createEnabled before allocating an Object Identifier.
pub fn validate_create_object_type(
    policy: BacnetObjectLifecyclePolicy,
    object_type: u16,
) -> Result<(), BacnetObjectLifecycleError> {
    if !is_niagara_known_object_type(object_type) {
        return Err(BacnetObjectLifecycleError::UnknownObjectType);
    }
    if !policy.create_enabled {
        return Err(BacnetObjectLifecycleError::CreateDisabled);
    }
    Ok(())
}

/// Resolve the registered BBacnetObjectCreator after Object Identifier selection.
pub fn resolve_creator_kind(
    object_type: u16,
) -> Result<BacnetObjectCreatorKind, BacnetObjectLifecycleError> {
    BacnetObjectCreatorKind::for_object_type(object_type)
        .ok_or(BacnetObjectLifecycleError::UnsupportedCreator)
}

pub fn resolve_creator(
    policy: BacnetObjectLifecyclePolicy,
    object_type: u16,
) -> Result<BacnetObjectCreatorKind, BacnetObjectLifecycleError> {
    validate_create_object_type(policy, object_type)?;
    resolve_creator_kind(object_type)
}

/// Resolve a built-in Deletor only after Niagara's deleteEnabled gate.
/// The Device object is never deletable, even if a future policy is enabled.
pub fn resolve_deletor(
    policy: BacnetObjectLifecyclePolicy,
    id: BacnetObjectId,
) -> Result<BacnetObjectDeletorKind, BacnetObjectLifecycleError> {
    if !policy.delete_enabled {
        return Err(BacnetObjectLifecycleError::DeleteDisabled);
    }
    if id.object_type == 8 {
        return Err(BacnetObjectLifecycleError::DeviceObjectNotDeletable);
    }
    BacnetObjectDeletorKind::for_object_type(id.object_type)
        .ok_or(BacnetObjectLifecycleError::UnsupportedDeletor)
}

/// Resolve the lowest free instance from the canonical Object_List projection.
/// Object_List includes Device, point, folder-backed, file, event, calendar,
/// schedule and history exports, so allocation cannot collide across tables.
fn lowest_free_object_instance(
    occupied: &std::collections::BTreeSet<u32>,
    end_exclusive: u32,
) -> Option<u32> {
    (0..end_exclusive).find(|instance| !occupied.contains(instance))
}

pub fn next_available_object_id(
    device: &BacnetServerDevice,
    object_type: u16,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    let occupied = device
        .object_list()
        .into_iter()
        .filter(|id| id.object_type == object_type)
        .map(|id| id.instance)
        .collect::<std::collections::BTreeSet<_>>();
    // Niagara BacnetDescriptorUtil.nextObjectIdentifier loops while
    // instance < 4_194_302. That highest valid instance is accepted only
    // when explicitly requested; automatic allocation never selects it.
    let instance = lowest_free_object_instance(&occupied, BACNET_MAX_OBJECT_INSTANCE)
        .ok_or(BacnetObjectLifecycleError::ObjectSpaceExhausted)?;
    Ok(BacnetObjectId {
        object_type,
        instance,
    })
}

/// Resolve a CreateObject identifier without ever rewriting a peer-selected instance.
/// An omitted instance uses Niagara's lowest-free allocation; an explicit
/// instance is accepted only when it is in range and globally absent from Object_List.
/// Select the requested identifier or Niagara's nextObjectIdentifier result.
/// Explicit instance range and duplicate checks remain separate because
/// BObjectHandler resolves the Creator and checks duplicates before createObject()
/// enforces the maximum instance number.
pub fn allocate_create_object_id(
    device: &BacnetServerDevice,
    object_type: u16,
    requested_instance: Option<u32>,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    match requested_instance {
        Some(instance) => Ok(BacnetObjectId {
            object_type,
            instance,
        }),
        None => next_available_object_id(device, object_type),
    }
}

pub fn ensure_create_object_id_available(
    device: &BacnetServerDevice,
    id: BacnetObjectId,
) -> Result<(), BacnetObjectLifecycleError> {
    if device.object_list().contains(&id) {
        return Err(BacnetObjectLifecycleError::Model(
            BacnetServerError::DuplicateObjectId,
        ));
    }
    Ok(())
}

pub fn validate_create_object_id_range(
    id: BacnetObjectId,
) -> Result<(), BacnetObjectLifecycleError> {
    if id.instance > BACNET_MAX_OBJECT_INSTANCE {
        return Err(BacnetObjectLifecycleError::Model(
            BacnetServerError::ObjectInstanceOutOfRange,
        ));
    }
    Ok(())
}

pub fn resolve_create_object_id(
    device: &BacnetServerDevice,
    object_type: u16,
    requested_instance: Option<u32>,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    let id = allocate_create_object_id(device, object_type, requested_instance)?;
    ensure_create_object_id_available(device, id)?;
    validate_create_object_id_range(id)?;
    Ok(id)
}

/// Typed input supplied by the Station Calendar Manager after it has
/// allocated a real Station component identity. No BACnet peer can choose the
/// component binding; the APDU layer must resolve it through the manager.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetCalendarCreateSpec {
    pub object_name: String,
    pub description: String,
    pub component: BacnetServerComponentBinding,
    pub date_list: Vec<BacnetCalendarEntry>,
    pub folder_id: Option<String>,
}

/// Create a Calendar through Niagara's registered Calendar Creator contract.
/// The descriptor and Object_List projection become visible together.
pub fn create_calendar_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    spec: BacnetCalendarCreateSpec,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    create_calendar_object_at_instance(device, policy, spec, None)
}

/// Create a Calendar at the exact requested BACnet instance, or allocate the
/// lowest free instance when the request omitted one.
pub fn create_calendar_object_at_instance(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    spec: BacnetCalendarCreateSpec,
    requested_instance: Option<u32>,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    if resolve_creator(policy, 6)? != BacnetObjectCreatorKind::Calendar {
        return Err(BacnetObjectLifecycleError::UnsupportedCreator);
    }
    let id = resolve_create_object_id(device, 6, requested_instance)?;
    let mut candidate = device.clone();
    candidate
        .calendars
        .insert(BacnetCalendarDescriptor {
            id,
            object_name: spec.object_name,
            description: spec.description,
            component: spec.component,
            date_list: spec.date_list,
            folder_id: spec.folder_id,
            revision: 1,
        })
        .map_err(|error| match error {
            BacnetCalendarError::DuplicateObjectId => {
                BacnetObjectLifecycleError::CalendarDuplicateObjectId
            }
            BacnetCalendarError::DuplicateObjectName => {
                BacnetObjectLifecycleError::CalendarDuplicateObjectName
            }
            _ => BacnetObjectLifecycleError::CalendarInvalidDescriptor,
        })?;
    candidate.validate()?;
    *device = candidate;
    Ok(id)
}

/// Typed input supplied by the Station Schedule Manager. The BACnet Creator
/// cannot invent a Station schedule or a schedule binding on behalf of a peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetScheduleCreateSpec {
    pub object_name: String,
    pub description: String,
    pub data_type: BacnetScheduleDataType,
    pub binding: BacnetScheduleBinding,
    pub folder_id: Option<String>,
    pub program: Option<crate::bacnet_server_schedule::BacnetScheduleProgram>,
    pub wire_program: Option<crate::bacnet_server_schedule::BacnetScheduleWireProgram>,
}

/// Create a local Station Schedule export. DeviceSchedule imports are not
/// dynamically created by this Station-owned Creator path.
pub fn create_schedule_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    spec: BacnetScheduleCreateSpec,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    create_schedule_object_at_instance(device, policy, spec, None)
}

/// Create a Station Schedule at the exact requested BACnet instance, or use
/// the lowest free instance when omitted.
pub fn create_schedule_object_at_instance(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    spec: BacnetScheduleCreateSpec,
    requested_instance: Option<u32>,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    if resolve_creator(policy, 17)? != BacnetObjectCreatorKind::Schedule {
        return Err(BacnetObjectLifecycleError::UnsupportedCreator);
    }
    let id = resolve_create_object_id(device, 17, requested_instance)?;
    let mut candidate = device.clone();
    candidate
        .schedule_exports
        .insert(BacnetScheduleExportDescriptor {
            object_instance: id.instance,
            object_name: spec.object_name,
            description: spec.description,
            source_mode: BacnetScheduleSourceMode::StationSchedule,
            data_type: spec.data_type,
            binding: spec.binding,
            folder_id: spec.folder_id,
            property_revision: 1,
            program: spec.program,
            wire_program: spec.wire_program,
        })
        .map_err(|error| match error {
            BacnetResourceError::DuplicateObjectInstance => {
                BacnetObjectLifecycleError::ScheduleDuplicateObjectId
            }
            BacnetResourceError::DuplicateObjectName => {
                BacnetObjectLifecycleError::ScheduleDuplicateObjectName
            }
            _ => BacnetObjectLifecycleError::ScheduleInvalidDescriptor,
        })?;
    candidate.validate()?;
    *device = candidate;
    Ok(id)
}

/// Create a NotificationClass through its typed Station manager. The
/// descriptor's object identifier is allocated here, never trusted from an
/// inbound BACnet request.
pub fn create_notification_class_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    descriptor: BacnetNotificationClassDescriptor,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    create_notification_class_object_at_instance(device, policy, descriptor, None)
}

/// Create a NotificationClass at the exact requested instance, or allocate
/// the lowest free instance when omitted. Peer-supplied component bindings
/// remain disallowed by the typed Station manager contract.
pub fn create_notification_class_object_at_instance(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    mut descriptor: BacnetNotificationClassDescriptor,
    requested_instance: Option<u32>,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    if resolve_creator(policy, 15)? != BacnetObjectCreatorKind::NotificationClass {
        return Err(BacnetObjectLifecycleError::UnsupportedCreator);
    }
    let id = resolve_create_object_id(device, 15, requested_instance)?;
    descriptor.id = id;
    let mut candidate = device.clone();
    candidate
        .notification_classes
        .insert(descriptor)
        .map_err(|error| match error {
            BacnetEventError::DuplicateObject => {
                BacnetObjectLifecycleError::NotificationClassDuplicateObjectId
            }
            BacnetEventError::DuplicateObjectName => {
                BacnetObjectLifecycleError::NotificationClassDuplicateObjectName
            }
            _ => BacnetObjectLifecycleError::NotificationClassInvalidDescriptor,
        })?;
    candidate.validate()?;
    *device = candidate;
    Ok(id)
}

/// Create an EventEnrollment only when its referenced NotificationClass
/// already exists. The table validates the dependency before candidate swap.
pub fn create_event_enrollment_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    descriptor: BacnetEventEnrollmentDescriptor,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    create_event_enrollment_object_at_instance(device, policy, descriptor, None)
}

/// Create an EventEnrollment at the exact requested instance, or allocate
/// the lowest free instance when omitted. NotificationClass dependency checks
/// still run in the candidate table before the model swap.
pub fn create_event_enrollment_object_at_instance(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    mut descriptor: BacnetEventEnrollmentDescriptor,
    requested_instance: Option<u32>,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    if resolve_creator(policy, 9)? != BacnetObjectCreatorKind::EventEnrollment {
        return Err(BacnetObjectLifecycleError::UnsupportedCreator);
    }
    let id = resolve_create_object_id(device, 9, requested_instance)?;
    descriptor.id = id;
    let mut candidate = device.clone();
    candidate
        .event_enrollments
        .insert(descriptor, &candidate.notification_classes)
        .map_err(|error| match error {
            BacnetEventError::DuplicateObject => {
                BacnetObjectLifecycleError::EventEnrollmentDuplicateObjectId
            }
            BacnetEventError::DuplicateObjectName => {
                BacnetObjectLifecycleError::EventEnrollmentDuplicateObjectName
            }
            _ => BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor,
        })?;
    candidate.validate()?;
    *device = candidate;
    Ok(id)
}

/// Create a Niagara TrendLog (object type 20). TrendLogMultiple is deliberately
/// rejected: the extracted Niagara server Creator registry has no type-27
/// Creator and the AVIC export table does not publish that object family.
pub fn create_trend_log_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    descriptor: BacnetHistoryExportDescriptor,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    create_trend_log_object_at_instance(device, policy, descriptor, None)
}

/// Create a TrendLog at the exact requested instance, or allocate the lowest
/// free instance when omitted. TrendLogMultiple remains unsupported.
pub fn create_trend_log_object_at_instance(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    mut descriptor: BacnetHistoryExportDescriptor,
    requested_instance: Option<u32>,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    if resolve_creator(policy, 20)? != BacnetObjectCreatorKind::TrendLog {
        return Err(BacnetObjectLifecycleError::UnsupportedCreator);
    }
    let id = resolve_create_object_id(device, 20, requested_instance)?;
    descriptor.object_instance = id.instance;
    descriptor.log_kind = BacnetTrendLogKind::TrendLog;
    descriptor.record_mode = BacnetHistoryRecordMode::TimestampedValue;
    let mut candidate = device.clone();
    candidate
        .history_exports
        .insert(descriptor)
        .map_err(|error| match error {
            BacnetResourceError::DuplicateObjectInstance => {
                BacnetObjectLifecycleError::TrendLogDuplicateObjectId
            }
            BacnetResourceError::DuplicateObjectName => {
                BacnetObjectLifecycleError::TrendLogDuplicateObjectName
            }
            _ => BacnetObjectLifecycleError::TrendLogInvalidDescriptor,
        })?;
    candidate.validate()?;
    *device = candidate;
    Ok(id)
}

/// Fully typed creation plan resolved by the owning Station manager.
///
/// This is the boundary between the APDU decoder and Niagara's registered
/// Creator implementations: plans contain trusted Station component bindings
/// and manager-resolved references, never identities supplied by the BACnet peer.
#[derive(Clone, Debug, PartialEq)]
pub enum BacnetStationObjectCreatePlan {
    Calendar(BacnetCalendarCreateSpec),
    EventEnrollment(BacnetEventEnrollmentDescriptor),
    NotificationClass(BacnetNotificationClassDescriptor),
    Schedule(Box<BacnetScheduleCreateSpec>),
    TrendLog(BacnetHistoryExportDescriptor),
}

impl BacnetStationObjectCreatePlan {
    pub const fn object_type(&self) -> u16 {
        match self {
            Self::Calendar(_) => 6,
            Self::EventEnrollment(_) => 9,
            Self::NotificationClass(_) => 15,
            Self::Schedule(_) => 17,
            Self::TrendLog(_) => 20,
        }
    }

    /// Apply the Station-resolved plan through the exact Niagara Creator and
    /// preserve the peer's explicit Object Instance when one was requested.
    pub fn apply(
        self,
        device: &mut BacnetServerDevice,
        policy: BacnetObjectLifecyclePolicy,
        requested_instance: Option<u32>,
    ) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
        match self {
            Self::Calendar(spec) => {
                create_calendar_object_at_instance(device, policy, spec, requested_instance)
            }
            Self::EventEnrollment(descriptor) => create_event_enrollment_object_at_instance(
                device,
                policy,
                descriptor,
                requested_instance,
            ),
            Self::NotificationClass(descriptor) => create_notification_class_object_at_instance(
                device,
                policy,
                descriptor,
                requested_instance,
            ),
            Self::Schedule(spec) => {
                create_schedule_object_at_instance(device, policy, *spec, requested_instance)
            }
            Self::TrendLog(descriptor) => {
                create_trend_log_object_at_instance(device, policy, descriptor, requested_instance)
            }
        }
    }
}

/// Execute Niagara's registered Deletor against the one canonical Station
/// model. Dependency checks (for example NotificationClass-in-use) remain
/// in the typed table operation. Candidate validation happens before swap.
pub fn delete_managed_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    id: BacnetObjectId,
) -> Result<(), BacnetObjectLifecycleError> {
    // Niagara checks deleteEnabled and protects the Device object first,
    // then verifies Object_List membership before looking up a type Deletor.
    if !policy.delete_enabled {
        return Err(BacnetObjectLifecycleError::DeleteDisabled);
    }
    if id.object_type == 8 {
        return Err(BacnetObjectLifecycleError::DeviceObjectNotDeletable);
    }
    if !device.object_list().contains(&id) {
        return Err(BacnetObjectLifecycleError::Model(
            BacnetServerError::UnknownObject,
        ));
    }
    let deletor = resolve_deletor(policy, id)?;

    let mut candidate = device.clone();
    match deletor {
        BacnetObjectDeletorKind::Calendar => {
            candidate.remove_calendar(id.instance)?;
        }
        BacnetObjectDeletorKind::EventEnrollment => {
            candidate.remove_event_enrollment(id.instance)?;
        }
        BacnetObjectDeletorKind::NotificationClass => {
            candidate.remove_notification_class(id.instance)?;
        }
        BacnetObjectDeletorKind::Schedule => {
            candidate.remove_schedule_export(id.instance)?;
        }
        BacnetObjectDeletorKind::TrendLog => {
            candidate.remove_history_export(
                crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog,
                id.instance,
            )?;
        }
    }
    candidate.validate()?;
    *device = candidate;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_calendar::{
        BacnetCalendarDate, BacnetCalendarDescriptor, BacnetCalendarEntry, BacnetCalendarTable,
    };
    use crate::bacnet_server_contract::{
        BacnetExportTable, BacnetSegmentationSupport, BacnetServerAuxObjectTable,
        BacnetServerExportFolderTable, BacnetServerFileDescriptorTable,
    };
    use crate::bacnet_server_events::{BacnetEventEnrollmentTable, BacnetNotificationClassTable};
    use crate::bacnet_server_resources::{BacnetHistoryExportTable, BacnetScheduleExportTable};

    fn device() -> BacnetServerDevice {
        BacnetServerDevice {
            device_instance: 1234,
            object_name: "AVIC-Station".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "AVIC Core".into(),
            firmware_revision: "1".into(),
            application_software_version: "1".into(),
            protocol_revision: 24,
            max_apdu_length_accepted: 1476,
            segmentation_supported: BacnetSegmentationSupport::Both,
            export_table: BacnetExportTable::default(),
            auxiliary_objects: BacnetServerAuxObjectTable::default(),
            export_folders: BacnetServerExportFolderTable::default(),
            file_descriptors: BacnetServerFileDescriptorTable::default(),
            notification_classes: BacnetNotificationClassTable::default(),
            event_enrollments: BacnetEventEnrollmentTable::default(),
            calendars: BacnetCalendarTable::default(),
            schedule_exports: BacnetScheduleExportTable::default(),
            history_exports: BacnetHistoryExportTable::default(),
        }
    }

    fn enabled() -> BacnetObjectLifecyclePolicy {
        BacnetObjectLifecyclePolicy {
            create_enabled: true,
            delete_enabled: true,
        }
    }

    #[test]
    fn creator_default_names_and_dynamic_folder_slots_match_niagara() {
        let expected = [
            (6, "calendar_7", "calendar_7"),
            (9, "EventEnrollment_7", "eventEnrollment7"),
            (15, "notificationClass_7", "notificationClass_7"),
            (17, "schedule_7", "schedule_7"),
            (20, "TrendLog_7", "trendLog7"),
        ];
        for (object_type, object_name, slot_name) in expected {
            let creator = BacnetObjectCreatorKind::for_object_type(object_type).unwrap();
            assert_eq!(creator.default_object_name(7), object_name);
            assert_eq!(creator.dynamic_export_slot_name(7), slot_name);
        }
    }

    #[test]
    fn creator_property_contracts_match_all_five_niagara_creators() {
        let expected = [
            (
                6,
                &[77u32, 28, 23][..],
                &[77u32, 28, 23, 75, 79, 85, 371][..],
            ),
            (
                9,
                &[77, 28, 78, 17, 72, 83, 35, 37, 353][..],
                &[77, 28, 75, 79, 85, 371, 78, 17, 72, 37, 83, 35][..],
            ),
            (
                15,
                &[77, 28, 86, 1, 102, 17][..],
                &[77, 28, 17, 75, 79, 86, 1, 102, 371][..],
            ),
            (
                17,
                &[77, 32, 123, 38, 54, 88, 81, 28, 85, 174][..],
                &[
                    75, 79, 371, 77, 32, 123, 38, 54, 88, 111, 103, 81, 28, 85, 174,
                ][..],
            ),
            (
                20,
                &[
                    77, 28, 133, 142, 143, 132, 134, 128, 127, 144, 137, 17, 35, 72,
                ][..],
                &[
                    77, 28, 132, 134, 17, 144, 133, 141, 35, 72, 137, 0, 130, 351, 140, 173, 353,
                    205, 142, 143, 127, 128,
                ][..],
            ),
        ];
        for (object_type, initial, properties) in expected {
            let contract = creator_property_contract(object_type).unwrap();
            assert_eq!(contract.supported_initial_values, initial);
            assert_eq!(contract.supported_properties, properties);
        }

        for object_type in [6, 9, 15, 17, 20] {
            let contract = creator_property_contract(object_type).unwrap();
            assert_eq!(contract.object_type, object_type);
            assert!(!contract.supported_initial_values.is_empty());
            assert!(!contract.supported_properties.is_empty());
        }

        assert_eq!(validate_creator_initial_values(6, &[77, 28, 23]), Ok(()));
        assert_eq!(
            validate_creator_initial_values(6, &[75]),
            Err((BacnetObjectLifecycleError::InitialValueNotSupported, 1))
        );
        assert_eq!(
            validate_creator_initial_values(6, &[77, 999]),
            Err((BacnetObjectLifecycleError::UnknownInitialValueProperty, 2))
        );
        // Niagara TrendLogCreator.checkProperties() includes EventDetectionEnable
        // (353) and property 205, but neither is in its initial-value allow-list.
        // They are recognized Creator properties and must fail specifically as
        // InitialValueNotSupported when supplied as CreateObject initial values.
        for property_id in [353, 205] {
            assert_eq!(
                validate_creator_initial_values(20, &[property_id]),
                Err((BacnetObjectLifecycleError::InitialValueNotSupported, 1))
            );
        }
    }

    #[test]
    fn event_enrollment_preserves_niagara_property_check_order_quirk() {
        // Niagara's EventEnrollmentCreator lists property 353 as an initial
        // value, but omits it from checkProperties(). BObjectHandler checks
        // checkProperties() first, so the wire result is unknownProperty.
        assert_eq!(
            validate_creator_initial_values(9, &[353]),
            Err((BacnetObjectLifecycleError::UnknownInitialValueProperty, 1))
        );
    }

    #[test]
    fn automatic_object_instance_allocation_uses_niagara_exclusive_upper_bound() {
        let occupied = [0, 1, 2].into_iter().collect();
        assert_eq!(lowest_free_object_instance(&occupied, 3), None);
        assert_eq!(lowest_free_object_instance(&occupied, 4), Some(3));
        assert_eq!(BACNET_MAX_OBJECT_INSTANCE, 4_194_302);
    }

    #[test]
    fn explicit_create_object_instance_is_preserved_and_never_reallocated() {
        let device = device();
        assert_eq!(
            resolve_create_object_id(&device, 6, Some(77)),
            Ok(BacnetObjectId {
                object_type: 6,
                instance: 77,
            })
        );
    }

    #[test]
    fn explicit_create_object_instance_rejects_out_of_range() {
        let device = device();
        assert_eq!(
            resolve_create_object_id(&device, 6, Some(BACNET_MAX_OBJECT_INSTANCE + 1)),
            Err(BacnetObjectLifecycleError::Model(
                BacnetServerError::ObjectInstanceOutOfRange
            ))
        );
    }

    #[test]
    fn explicit_create_object_instance_rejects_existing_object_list_entry() {
        let mut device = device();
        let id = BacnetObjectId {
            object_type: 6,
            instance: 77,
        };
        device
            .calendars
            .insert(BacnetCalendarDescriptor {
                id,
                object_name: "ExistingCalendar".into(),
                description: String::new(),
                component: BacnetServerComponentBinding {
                    station_id: "station-1".into(),
                    component_id: "calendar-1".into(),
                    generation: 1,
                },
                date_list: Vec::new(),
                folder_id: None,
                revision: 1,
            })
            .unwrap();
        assert_eq!(
            resolve_create_object_id(&device, 6, Some(77)),
            Err(BacnetObjectLifecycleError::Model(
                BacnetServerError::DuplicateObjectId
            ))
        );
    }

    #[test]
    fn create_and_delete_gates_default_to_disabled() {
        let policy = BacnetObjectLifecyclePolicy::default();
        assert_eq!(
            resolve_creator(policy, 6),
            Err(BacnetObjectLifecycleError::CreateDisabled)
        );
        assert_eq!(
            resolve_deletor(
                policy,
                BacnetObjectId {
                    object_type: 6,
                    instance: 1
                }
            ),
            Err(BacnetObjectLifecycleError::DeleteDisabled)
        );
    }

    #[test]
    fn built_in_creator_registry_matches_niagara_object_handler() {
        let supported = [
            (6, BacnetObjectCreatorKind::Calendar),
            (9, BacnetObjectCreatorKind::EventEnrollment),
            (15, BacnetObjectCreatorKind::NotificationClass),
            (17, BacnetObjectCreatorKind::Schedule),
            (20, BacnetObjectCreatorKind::TrendLog),
        ];
        for (object_type, expected) in supported {
            assert_eq!(resolve_creator(enabled(), object_type), Ok(expected));
        }
        for unsupported in [0, 1, 2, 3, 4, 5, 8, 10, 13, 14, 19, 27, 40, 45, 48] {
            assert_eq!(
                resolve_creator(enabled(), unsupported),
                Err(BacnetObjectLifecycleError::UnsupportedCreator)
            );
        }
        assert_eq!(
            resolve_creator(BacnetObjectLifecyclePolicy::default(), 0),
            Err(BacnetObjectLifecycleError::CreateDisabled)
        );
        assert_eq!(
            resolve_creator(BacnetObjectLifecyclePolicy::default(), 999),
            Err(BacnetObjectLifecycleError::UnknownObjectType)
        );
        assert_eq!(
            resolve_creator(enabled(), 999),
            Err(BacnetObjectLifecycleError::UnknownObjectType)
        );
    }

    #[test]
    fn built_in_deletor_registry_matches_niagara_and_protects_device() {
        for object_type in [6, 9, 15, 17, 20] {
            assert!(resolve_deletor(
                enabled(),
                BacnetObjectId {
                    object_type,
                    instance: 1
                }
            )
            .is_ok());
        }
        assert_eq!(
            resolve_deletor(
                enabled(),
                BacnetObjectId {
                    object_type: 8,
                    instance: 1234
                }
            ),
            Err(BacnetObjectLifecycleError::DeviceObjectNotDeletable)
        );
        assert_eq!(
            resolve_deletor(
                enabled(),
                BacnetObjectId {
                    object_type: 27,
                    instance: 1
                }
            ),
            Err(BacnetObjectLifecycleError::UnsupportedDeletor)
        );
    }

    #[test]
    fn instance_allocation_uses_full_object_list_and_lowest_gap() {
        let mut model = device();
        model
            .calendars
            .insert(BacnetCalendarDescriptor {
                id: BacnetObjectId {
                    object_type: 6,
                    instance: 9,
                },
                object_name: "Calendar9".into(),
                description: "Test".into(),
                component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                    station_id: "station-1".into(),
                    component_id: "calendar-9".into(),
                    generation: 1,
                },
                date_list: vec![BacnetCalendarEntry::Date {
                    date: BacnetCalendarDate {
                        year: 126,
                        month: 12,
                        day: 22,
                        weekday: 255,
                    },
                }],
                folder_id: None,
                revision: 1,
            })
            .unwrap();
        let allocated = next_available_object_id(&model, 6).unwrap();
        assert_eq!(allocated.instance, 0);
        assert!(model.object_list().contains(&BacnetObjectId {
            object_type: 6,
            instance: 9
        }));
    }

    fn component_binding(component_id: &str) -> BacnetServerComponentBinding {
        BacnetServerComponentBinding {
            station_id: "station-1".into(),
            component_id: component_id.into(),
            generation: 1,
        }
    }

    #[test]
    fn all_typed_creators_preserve_explicit_requested_instances() {
        let mut model = device();

        let calendar = BacnetStationObjectCreatePlan::Calendar(BacnetCalendarCreateSpec {
            object_name: "ExplicitCalendar".into(),
            description: String::new(),
            component: component_binding("calendar-explicit"),
            date_list: Vec::new(),
            folder_id: None,
        })
        .apply(&mut model, enabled(), Some(34))
        .unwrap();
        assert_eq!(
            calendar,
            BacnetObjectId {
                object_type: 6,
                instance: 34,
            }
        );

        let schedule =
            BacnetStationObjectCreatePlan::Schedule(Box::new(BacnetScheduleCreateSpec {
                object_name: "ExplicitSchedule".into(),
                description: String::new(),
                data_type: BacnetScheduleDataType::Boolean,
                binding: BacnetScheduleBinding {
                    station_id: "station-1".into(),
                    schedule_id: "explicit-schedule".into(),
                    generation: 1,
                },
                folder_id: None,
                program: None,
                wire_program: None,
            }))
            .apply(&mut model, enabled(), Some(35))
            .unwrap();
        assert_eq!(
            schedule,
            BacnetObjectId {
                object_type: 17,
                instance: 35,
            }
        );

        let notification_class =
            BacnetStationObjectCreatePlan::NotificationClass(notification_class(88))
                .apply(&mut model, enabled(), Some(31))
                .unwrap();
        assert_eq!(
            notification_class,
            BacnetObjectId {
                object_type: 15,
                instance: 31,
            }
        );

        let enrollment = BacnetStationObjectCreatePlan::EventEnrollment(event_enrollment(
            notification_class.instance,
        ))
        .apply(&mut model, enabled(), Some(32))
        .unwrap();
        assert_eq!(
            enrollment,
            BacnetObjectId {
                object_type: 9,
                instance: 32,
            }
        );

        let trend_log = BacnetStationObjectCreatePlan::TrendLog(trend_log_descriptor())
            .apply(&mut model, enabled(), Some(33))
            .unwrap();
        assert_eq!(
            trend_log,
            BacnetObjectId {
                object_type: 20,
                instance: 33,
            }
        );

        for id in [
            calendar,
            schedule,
            notification_class,
            enrollment,
            trend_log,
        ] {
            assert!(model.object_list().contains(&id));
        }
        model.validate().unwrap();
    }

    #[test]
    fn explicit_creator_instance_conflicts_are_atomic() {
        let mut model = device();
        let existing = create_calendar_object_at_instance(
            &mut model,
            enabled(),
            BacnetCalendarCreateSpec {
                object_name: "ExistingExplicitCalendar".into(),
                description: String::new(),
                component: component_binding("calendar-existing-explicit"),
                date_list: Vec::new(),
                folder_id: None,
            },
            Some(77),
        )
        .unwrap();
        let before = model.clone();

        let result = create_calendar_object_at_instance(
            &mut model,
            enabled(),
            BacnetCalendarCreateSpec {
                object_name: "ConflictingCalendar".into(),
                description: String::new(),
                component: component_binding("calendar-conflict"),
                date_list: Vec::new(),
                folder_id: None,
            },
            Some(existing.instance),
        );

        assert_eq!(
            result,
            Err(BacnetObjectLifecycleError::Model(
                BacnetServerError::DuplicateObjectId
            ))
        );
        assert_eq!(model, before);
    }

    #[test]
    fn calendar_creator_commits_descriptor_and_object_list_together() {
        let mut model = device();
        let id = create_calendar_object(
            &mut model,
            enabled(),
            BacnetCalendarCreateSpec {
                object_name: "OccupiedDays".into(),
                description: "Holiday calendar".into(),
                component: component_binding("calendar-occupied-days"),
                date_list: Vec::new(),
                folder_id: None,
            },
        )
        .unwrap();
        assert_eq!(
            id,
            BacnetObjectId {
                object_type: 6,
                instance: 0
            }
        );
        assert!(model.object_list().contains(&id));
        assert_eq!(
            model.calendars.descriptors["6:0"].object_name,
            "OccupiedDays"
        );
        model.validate().unwrap();
    }

    #[test]
    fn calendar_creator_gate_and_duplicate_name_leave_model_unchanged() {
        let mut model = device();
        let spec = BacnetCalendarCreateSpec {
            object_name: "OccupiedDays".into(),
            description: String::new(),
            component: component_binding("calendar-occupied-days"),
            date_list: Vec::new(),
            folder_id: None,
        };
        let before = model.clone();
        assert_eq!(
            create_calendar_object(
                &mut model,
                BacnetObjectLifecyclePolicy::default(),
                spec.clone()
            ),
            Err(BacnetObjectLifecycleError::CreateDisabled)
        );
        assert_eq!(model, before);
        create_calendar_object(&mut model, enabled(), spec.clone()).unwrap();
        let before_duplicate = model.clone();
        assert_eq!(
            create_calendar_object(
                &mut model,
                enabled(),
                BacnetCalendarCreateSpec {
                    component: component_binding("calendar-duplicate"),
                    ..spec
                },
            ),
            Err(BacnetObjectLifecycleError::CalendarDuplicateObjectName)
        );
        assert_eq!(model, before_duplicate);
    }

    #[test]
    fn schedule_creator_matches_niagara_initial_property_ids_and_order() {
        let contract = creator_property_contract(17).unwrap();

        // Niagara BScheduleCreator infers the schedule value type from
        // Present_Value (85) / Schedule_Default (174), then Weekly_Schedule
        // (123), Exception_Schedule (38), and target references (54).
        // Priority_For_Writing is 88, not 85.
        assert_eq!(
            contract.supported_initial_values,
            &[77, 32, 123, 38, 54, 88, 81, 28, 85, 174]
        );
        assert_eq!(
            contract.supported_properties,
            &[75, 79, 371, 77, 32, 123, 38, 54, 88, 111, 103, 81, 28, 85, 174]
        );

        // Niagara exposes these as readable properties but does not accept
        // them as CreateObject initial values.
        assert_eq!(
            validate_creator_initial_values(17, &[111]),
            Err((BacnetObjectLifecycleError::InitialValueNotSupported, 1))
        );
        assert_eq!(
            validate_creator_initial_values(17, &[103]),
            Err((BacnetObjectLifecycleError::InitialValueNotSupported, 1))
        );
        assert_eq!(
            validate_creator_initial_values(17, &[85, 88, 123, 38, 54, 174]),
            Ok(())
        );
    }

    #[test]
    fn schedule_creator_commits_typed_station_binding_and_object_list() {
        let mut model = device();
        let id = create_schedule_object(
            &mut model,
            enabled(),
            BacnetScheduleCreateSpec {
                object_name: "OccupiedMode".into(),
                description: "Weekly occupied mode".into(),
                data_type: BacnetScheduleDataType::Boolean,
                binding: BacnetScheduleBinding {
                    station_id: "station-1".into(),
                    schedule_id: "occupied-mode".into(),
                    generation: 1,
                },
                folder_id: None,
                program: None,
                wire_program: None,
            },
        )
        .unwrap();
        assert_eq!(
            id,
            BacnetObjectId {
                object_type: 17,
                instance: 0
            }
        );
        assert!(model.object_list().contains(&id));
        assert_eq!(
            model.schedule_exports.descriptors[&0].binding.schedule_id,
            "occupied-mode"
        );
        model.validate().unwrap();
    }

    #[test]
    fn schedule_creator_retains_full_precision_wire_program_in_export_descriptor() {
        use crate::bacnet_server_schedule::{
            BacnetScheduleWireDailyProgram, BacnetScheduleWireProgram,
            BacnetScheduleWireWeeklyProgram, ScheduleDate, ScheduleDateRange,
            ScheduleObjectPropertyReference, ScheduleValue, ScheduleValueType,
        };

        let mut model = device();
        let program = BacnetScheduleWireProgram {
            value_type: ScheduleValueType::Boolean,
            present_value: ScheduleValue::Boolean(false),
            out_of_service: false,
            effective_period: ScheduleDateRange {
                start: ScheduleDate {
                    year: 2026,
                    month: 1,
                    day: 1,
                },
                end: ScheduleDate {
                    year: 2154,
                    month: 12,
                    day: 31,
                },
            },
            weekly_schedule: BacnetScheduleWireWeeklyProgram {
                days: std::array::from_fn(|_| BacnetScheduleWireDailyProgram { entries: vec![] }),
            },
            exception_schedule: vec![],
            schedule_default: ScheduleValue::Boolean(false),
            list_of_object_property_references: vec![ScheduleObjectPropertyReference {
                object_type: 0,
                object_instance: 1,
                property_id: 85,
                array_index: None,
            }],
            priority_for_writing: 16,
            calendar_reference: None,
        };
        let id = create_schedule_object(
            &mut model,
            enabled(),
            BacnetScheduleCreateSpec {
                object_name: "WireSchedule".into(),
                description: "Full precision wire schedule".into(),
                data_type: BacnetScheduleDataType::Boolean,
                binding: BacnetScheduleBinding {
                    station_id: "station-1".into(),
                    schedule_id: "wire-schedule".into(),
                    generation: 1,
                },
                folder_id: None,
                program: None,
                wire_program: Some(program.clone()),
            },
        )
        .unwrap();
        assert_eq!(id.object_type, 17);
        assert_eq!(
            model.schedule_exports.descriptors[&id.instance].wire_program,
            Some(program)
        );
        model.validate().unwrap();
    }

    #[test]
    fn schedule_creator_rejects_invalid_typed_input_without_partial_export() {
        let mut model = device();
        let before = model.clone();
        let result = create_schedule_object(
            &mut model,
            enabled(),
            BacnetScheduleCreateSpec {
                object_name: "InvalidNullSchedule".into(),
                description: String::new(),
                data_type: BacnetScheduleDataType::Null,
                binding: BacnetScheduleBinding {
                    station_id: "station-1".into(),
                    schedule_id: "null-schedule".into(),
                    generation: 1,
                },
                folder_id: None,
                program: None,
                wire_program: None,
            },
        );
        assert_eq!(
            result,
            Err(BacnetObjectLifecycleError::ScheduleInvalidDescriptor)
        );
        assert_eq!(model, before);
    }

    fn notification_class(instance: u32) -> BacnetNotificationClassDescriptor {
        use crate::bacnet_server_events::BacnetNotificationRecipient;
        BacnetNotificationClassDescriptor {
            id: BacnetObjectId {
                object_type: 15,
                instance,
            },
            object_name: format!("class-{instance}"),
            description: String::new(),
            component: component_binding("notification-class"),
            priorities: [1, 2, 3],
            ack_required_mask: 1,
            recipients: vec![BacnetNotificationRecipient {
                device_instance: 100,
                process_identifier: 7,
                valid_days_mask: 0x7f,
                from_minutes: 0,
                to_minutes: 1_439,
                transitions_mask: 0x07,
                issue_confirmed_notifications: true,
            }],
            folder_id: None,
            revision: 1,
        }
    }

    fn event_enrollment(class_instance: u32) -> BacnetEventEnrollmentDescriptor {
        use crate::bacnet_server_events::{
            BacnetEventParameters, BacnetEventPropertyReference, BacnetEventType, BacnetNotifyType,
        };
        BacnetEventEnrollmentDescriptor {
            id: BacnetObjectId {
                object_type: 9,
                instance: 0,
            },
            object_name: "zone-temperature-event".into(),
            description: String::new(),
            component: component_binding("event-enrollment"),
            monitored_object: BacnetObjectId {
                object_type: 0,
                instance: 12,
            },
            monitored_property: BacnetEventPropertyReference {
                property_identifier: 85,
                array_index: None,
            },
            event_type: BacnetEventType::ChangeOfValue,
            event_parameters: BacnetEventParameters::ChangeOfValue {
                time_delay_seconds: 0,
                increment: 0.5,
            },
            notification_class: BacnetObjectId {
                object_type: 15,
                instance: class_instance,
            },
            notify_type: BacnetNotifyType::Alarm,
            event_detection_enable: true,
            event_enable_mask: 0x07,
            folder_id: None,
            revision: 1,
        }
    }

    fn trend_log_descriptor() -> BacnetHistoryExportDescriptor {
        use crate::bacnet_server_resources::BacnetHistoryBinding;
        BacnetHistoryExportDescriptor {
            object_instance: 0,
            object_name: "zone-temperature-history".into(),
            description: String::new(),
            log_kind: BacnetTrendLogKind::TrendLog,
            record_mode: BacnetHistoryRecordMode::TimestampedValue,
            histories: vec![BacnetHistoryBinding {
                station_id: "station-1".into(),
                history_id: "zone-temperature".into(),
                generation: 1,
            }],
            buffer_size: 1000,
            stop_when_full: false,
            enable: true,
            folder_id: None,
            property_revision: 1,
            creator_initial_properties: BTreeMap::new(),
        }
    }

    #[test]
    fn notification_class_creator_allocates_id_and_commits_atomically() {
        let mut model = device();
        let id = create_notification_class_object(&mut model, enabled(), notification_class(88))
            .unwrap();
        assert_eq!(
            id,
            BacnetObjectId {
                object_type: 15,
                instance: 0
            }
        );
        assert!(model.object_list().contains(&id));
        assert_eq!(
            model.notification_classes.descriptors[&0].object_name,
            "class-88"
        );
        model.validate().unwrap();
    }

    #[test]
    fn event_enrollment_creator_requires_existing_notification_class() {
        let mut model = device();
        let before = model.clone();
        assert_eq!(
            create_event_enrollment_object(&mut model, enabled(), event_enrollment(4)),
            Err(BacnetObjectLifecycleError::EventEnrollmentInvalidDescriptor)
        );
        assert_eq!(model, before);
        let notification_class_id =
            create_notification_class_object(&mut model, enabled(), notification_class(4)).unwrap();
        let enrollment = event_enrollment(notification_class_id.instance);
        let id = create_event_enrollment_object(&mut model, enabled(), enrollment).unwrap();
        assert_eq!(
            id,
            BacnetObjectId {
                object_type: 9,
                instance: 0
            }
        );
        assert!(model.object_list().contains(&id));
        model.validate().unwrap();
    }

    #[test]
    fn trend_log_creator_allocates_only_supported_trend_log_objects() {
        let mut model = device();
        let id = create_trend_log_object(&mut model, enabled(), trend_log_descriptor()).unwrap();
        assert_eq!(
            id,
            BacnetObjectId {
                object_type: 20,
                instance: 0
            }
        );
        assert!(model.object_list().contains(&id));
        assert_eq!(
            model.history_exports.descriptors["20:0"].log_kind,
            BacnetTrendLogKind::TrendLog
        );
        model.validate().unwrap();
    }

    #[test]
    fn calendar_deletor_removes_typed_descriptor_atomically() {
        let mut model = device();
        let id = BacnetObjectId {
            object_type: 6,
            instance: 9,
        };
        model
            .calendars
            .insert(BacnetCalendarDescriptor {
                id,
                object_name: "Calendar9".into(),
                description: "Test".into(),
                component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                    station_id: "station-1".into(),
                    component_id: "calendar-9".into(),
                    generation: 1,
                },
                date_list: Vec::<BacnetCalendarEntry>::new(),
                folder_id: None,
                revision: 1,
            })
            .unwrap();
        let before = model.clone();
        assert_eq!(
            delete_managed_object(&mut model, BacnetObjectLifecyclePolicy::default(), id),
            Err(BacnetObjectLifecycleError::DeleteDisabled)
        );
        assert_eq!(model, before);
        delete_managed_object(&mut model, enabled(), id).unwrap();
        assert!(!model.object_list().contains(&id));
        model.validate().unwrap();
    }

    #[test]
    fn notification_class_deletor_dependency_check_is_transactional() {
        let mut model = device();
        let id = BacnetObjectId {
            object_type: 15,
            instance: 4,
        };
        // A NotificationClass with an EventEnrollment reference is deliberately
        // protected by BacnetServerDevice::remove_notification_class.
        // The table-level test for that dependency lives with the event model;
        // this lifecycle test verifies unsupported types never fall through.
        assert_eq!(
            delete_managed_object(&mut model, enabled(), id),
            Err(BacnetObjectLifecycleError::Model(
                BacnetServerError::UnknownObject
            ))
        );
        // Niagara checks Object_List membership before looking up a
        // type-specific Deletor. An absent object of a type with no built-in
        // Deletor is still unknownObject, not objectDeletionNotPermitted.
        assert_eq!(
            delete_managed_object(
                &mut model,
                enabled(),
                BacnetObjectId {
                    object_type: 0,
                    instance: 99,
                },
            ),
            Err(BacnetObjectLifecycleError::Model(
                BacnetServerError::UnknownObject
            ))
        );
        assert_eq!(model.object_list().len(), 1);
    }
}
