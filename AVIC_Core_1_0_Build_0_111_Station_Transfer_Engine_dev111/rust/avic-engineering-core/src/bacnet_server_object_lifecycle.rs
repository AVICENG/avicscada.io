//! Niagara BObjectHandler / BBacnetObjectCreator / BBacnetObjectDeletor
//! semantics for the canonical Station-owned BACnet export model.
//!
//! This module is deliberately the single lifecycle implementation shared by
//! engineering managers and the inbound BACnet CreateObject/DeleteObject
//! dispatcher. It prepares a candidate model and swaps it only after every
//! identity, folder, binding and cross-table invariant validates. Transport
//! handlers must not create a second object registry or mutate this model.
//!
//! Create/Delete are disabled by default, matching Niagara's explicit
//! createEnabled/deleteEnabled gates. A caller must be an authenticated,
//! authorized Station command path before invoking these operations.

use crate::bacnet_server_contract::{
    BacnetExportObject, BacnetExportObjectType, BacnetObjectId, BacnetPointBinding,
    BacnetServerDevice, BacnetServerError, BacnetServerValue, BACNET_MAX_OBJECT_INSTANCE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetObjectLifecyclePolicy {
    pub create_enabled: bool,
    pub delete_enabled: bool,
}

impl Default for BacnetObjectLifecyclePolicy {
    fn default() -> Self {
        Self {
            create_enabled: false,
            delete_enabled: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BacnetCreatePointObject {
    pub id: BacnetObjectId,
    pub object_type: BacnetExportObjectType,
    pub object_name: String,
    pub description: String,
    pub point: BacnetPointBinding,
    pub folder_id: Option<String>,
    /// Optional initial Present_Value. Omitted values use the type-specific
    /// Niagara-compatible default selected by the registered creator.
    pub initial_value: Option<BacnetServerValue>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetObjectLifecycleError {
    CreateDisabled,
    DeleteDisabled,
    UnsupportedCreator,
    UnsupportedDeletor,
    ObjectSpaceExhausted,
    ObjectTypeMismatch,
    BindingMismatch,
    Model(BacnetServerError),
}

impl From<BacnetServerError> for BacnetObjectLifecycleError {
    fn from(value: BacnetServerError) -> Self {
        Self::Model(value)
    }
}

/// Type-specific creator registry. The supported point descriptor families
/// are exactly the point types represented by Niagara's export descriptors;
/// auxiliary object families require their own typed creators and are not
/// silently materialized as generic point objects.
fn default_value(
    object_type: BacnetExportObjectType,
) -> Result<BacnetServerValue, BacnetObjectLifecycleError> {
    match object_type {
        BacnetExportObjectType::AnalogInput
        | BacnetExportObjectType::AnalogOutput
        | BacnetExportObjectType::AnalogValue => Ok(BacnetServerValue::Real(0.0)),
        BacnetExportObjectType::BinaryInput
        | BacnetExportObjectType::BinaryOutput
        | BacnetExportObjectType::BinaryValue => Ok(BacnetServerValue::Boolean(false)),
        BacnetExportObjectType::MultiStateInput
        | BacnetExportObjectType::MultiStateOutput
        | BacnetExportObjectType::MultiStateValue
        | BacnetExportObjectType::PositiveIntegerValue => Ok(BacnetServerValue::Unsigned(1)),
        BacnetExportObjectType::CharacterStringValue => {
            Ok(BacnetServerValue::Text(String::new()))
        }
        BacnetExportObjectType::IntegerValue => Ok(BacnetServerValue::Signed(0)),
    }
}

fn create_point_descriptor(
    request: BacnetCreatePointObject,
) -> Result<BacnetExportObject, BacnetObjectLifecycleError> {
    if request.id.object_type != request.object_type.protocol_id() {
        return Err(BacnetObjectLifecycleError::ObjectTypeMismatch);
    }
    let initial = match request.initial_value {
        Some(value) => value,
        None => default_value(request.object_type)?,
    };
    let mut object = BacnetExportObject::new(
        request.id,
        request.object_type,
        request.object_name,
        request.point,
        initial,
    )?;
    object.description = request.description;
    object.folder_id = request.folder_id;
    object.validate()?;
    Ok(object)
}

/// Resolve the lowest free instance for a BACnet object type. The lookup
/// uses the canonical Object_List projection, so point, auxiliary, file,
/// alarm/event, schedule and history exports all participate in uniqueness.
pub fn next_available_object_id(
    device: &BacnetServerDevice,
    object_type: BacnetExportObjectType,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    let occupied = device
        .object_list()
        .into_iter()
        .filter(|id| id.object_type == object_type.protocol_id())
        .map(|id| id.instance)
        .collect::<std::collections::BTreeSet<_>>();
    let instance = (0..=BACNET_MAX_OBJECT_INSTANCE)
        .find(|instance| !occupied.contains(instance))
        .ok_or(BacnetObjectLifecycleError::ObjectSpaceExhausted)?;
    Ok(BacnetObjectId {
        object_type: object_type.protocol_id(),
        instance,
    })
}

/// CreateObject form where the caller omits Object_Identifier instance and
/// asks the canonical Export Table allocator for the next free instance.
pub fn create_point_object_auto(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    mut request: BacnetCreatePointObject,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    if !policy.create_enabled {
        return Err(BacnetObjectLifecycleError::CreateDisabled);
    }
    if request.id.object_type != request.object_type.protocol_id() {
        return Err(BacnetObjectLifecycleError::ObjectTypeMismatch);
    }
    request.id = next_available_object_id(device, request.object_type)?;
    create_point_object(device, policy, request)
}

/// Execute the same create operation for Workbench-style manager commands and
/// BACnet CreateObject after the caller has authenticated/authorized the
/// principal. The model update is all-or-nothing.
pub fn create_point_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    request: BacnetCreatePointObject,
) -> Result<BacnetObjectId, BacnetObjectLifecycleError> {
    if !policy.create_enabled {
        return Err(BacnetObjectLifecycleError::CreateDisabled);
    }
    let object = create_point_descriptor(request)?;
    let id = object.id;
    let mut candidate = device.clone();
    candidate.export_table.insert(object)?;
    candidate.validate()?;
    *device = candidate;
    Ok(id)
}

/// Remove only a point export object. The Station binding is supplied by the
/// trusted command context, never by untrusted BACnet APDU fields. Auxiliary
/// objects use their own Niagara creator/deletor and dependency checks.
pub fn delete_point_object(
    device: &mut BacnetServerDevice,
    policy: BacnetObjectLifecyclePolicy,
    id: BacnetObjectId,
    expected_binding: &BacnetPointBinding,
) -> Result<(), BacnetObjectLifecycleError> {
    if !policy.delete_enabled {
        return Err(BacnetObjectLifecycleError::DeleteDisabled);
    }
    let existing = device.export_table.get(id)?;
    if existing.point.station_id != expected_binding.station_id
        || existing.point.point_id != expected_binding.point_id
        || existing.point.generation != expected_binding.generation
    {
        return Err(BacnetObjectLifecycleError::BindingMismatch);
    }
    let mut candidate = device.clone();
    candidate.export_table.remove(id)?;
    candidate.validate()?;
    *device = candidate;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_contract::{
        BacnetExportObjectType, BacnetExportTable, BacnetServerAuxObjectTable,
        BacnetServerExportFolderTable, BacnetServerFileDescriptorTable,
        BacnetSegmentationSupport,
    };
    use crate::bacnet_server_calendar::BacnetCalendarTable;
    use crate::bacnet_server_events::{
        BacnetEventEnrollmentTable, BacnetNotificationClassTable,
    };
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

    fn binding() -> BacnetPointBinding {
        BacnetPointBinding {
            station_id: "station-1".into(),
            point_id: "point-1".into(),
            generation: 7,
        }
    }

    fn create_request(
        object_type: BacnetExportObjectType,
        object_type_id: u16,
    ) -> BacnetCreatePointObject {
        BacnetCreatePointObject {
            id: BacnetObjectId {
                object_type: object_type_id,
                instance: 42,
            },
            object_type,
            object_name: "CreatedPoint".into(),
            description: "Created through Niagara object creator".into(),
            point: binding(),
            folder_id: None,
            initial_value: None,
        }
    }

    #[test]
    fn create_is_disabled_by_default_and_does_not_mutate_the_model() {
        let mut model = device();
        let before = model.clone();
        let error = create_point_object(
            &mut model,
            BacnetObjectLifecyclePolicy::default(),
            create_request(BacnetExportObjectType::AnalogValue, 2),
        )
        .unwrap_err();
        assert_eq!(error, BacnetObjectLifecycleError::CreateDisabled);
        assert_eq!(model, before);
    }

    #[test]
    fn registered_point_creators_use_type_correct_defaults_and_object_ids() {
        let cases = [
            (
                BacnetExportObjectType::AnalogValue,
                2,
                BacnetServerValue::Real(0.0),
            ),
            (
                BacnetExportObjectType::BinaryValue,
                5,
                BacnetServerValue::Boolean(false),
            ),
            (
                BacnetExportObjectType::MultiStateValue,
                19,
                BacnetServerValue::Unsigned(1),
            ),
            (
                BacnetExportObjectType::CharacterStringValue,
                40,
                BacnetServerValue::Text(String::new()),
            ),
            (
                BacnetExportObjectType::IntegerValue,
                45,
                BacnetServerValue::Signed(0),
            ),
            (
                BacnetExportObjectType::PositiveIntegerValue,
                48,
                BacnetServerValue::Unsigned(1),
            ),
        ];
        for (object_type, type_id, expected) in cases {
            let mut model = device();
            let id = create_point_object(
                &mut model,
                BacnetObjectLifecyclePolicy {
                    create_enabled: true,
                    delete_enabled: false,
                },
                create_request(object_type, type_id),
            )
            .unwrap();
            assert_eq!(id.object_type, type_id);
            assert_eq!(model.export_table.get(id).unwrap().present_value, expected);
            model.validate().unwrap();
        }
    }

    #[test]
    fn create_rejects_type_mismatch_duplicate_identity_and_duplicate_name_atomically() {
        let mut model = device();
        let policy = BacnetObjectLifecyclePolicy {
            create_enabled: true,
            delete_enabled: true,
        };
        let mismatch = create_point_object(
            &mut model,
            policy,
            create_request(BacnetExportObjectType::AnalogValue, 1),
        );
        assert_eq!(
            mismatch,
            Err(BacnetObjectLifecycleError::ObjectTypeMismatch)
        );
        assert!(model.export_table.objects.is_empty());

        create_point_object(
            &mut model,
            policy,
            create_request(BacnetExportObjectType::AnalogValue, 2),
        )
        .unwrap();
        let mut duplicate_id = create_request(BacnetExportObjectType::AnalogValue, 2);
        duplicate_id.object_name = "DifferentName".into();
        assert!(matches!(
            create_point_object(&mut model, policy, duplicate_id),
            Err(BacnetObjectLifecycleError::Model(
                BacnetServerError::DuplicateObjectId
            ))
        ));
        let mut duplicate_name = create_request(BacnetExportObjectType::BinaryValue, 5);
        duplicate_name.id.instance = 43;
        assert!(matches!(
            create_point_object(&mut model, policy, duplicate_name),
            Err(BacnetObjectLifecycleError::Model(
                BacnetServerError::DuplicateObjectName
            ))
        ));
        assert_eq!(model.export_table.objects.len(), 1);
    }

    #[test]
    fn automatic_instance_allocation_uses_object_list_and_fills_lowest_gap() {
        let mut model = device();
        let policy = BacnetObjectLifecyclePolicy {
            create_enabled: true,
            delete_enabled: true,
        };
        let mut first = create_request(BacnetExportObjectType::AnalogValue, 2);
        first.id.instance = 9;
        create_point_object(&mut model, policy, first).unwrap();
        let mut second = create_request(BacnetExportObjectType::AnalogValue, 2);
        second.id.instance = 4;
        second.object_name = "SecondPoint".into();
        create_point_object(&mut model, policy, second).unwrap();
        let mut automatic = create_request(BacnetExportObjectType::AnalogValue, 2);
        automatic.id.instance = 999;
        automatic.object_name = "AutomaticallyAllocated".into();
        let allocated = create_point_object_auto(&mut model, policy, automatic).unwrap();
        assert_eq!(allocated.instance, 0);
        assert!(model.object_list().contains(&allocated));
    }

    #[test]
    fn delete_requires_explicit_enable_and_exact_station_point_generation() {
        let mut model = device();
        let policy = BacnetObjectLifecyclePolicy {
            create_enabled: true,
            delete_enabled: true,
        };
        let id = create_point_object(
            &mut model,
            policy,
            create_request(BacnetExportObjectType::AnalogValue, 2),
        )
        .unwrap();
        let mut stale = binding();
        stale.generation += 1;
        assert_eq!(
            delete_point_object(&mut model, policy, id, &stale),
            Err(BacnetObjectLifecycleError::BindingMismatch)
        );
        assert!(model.export_table.get(id).is_ok());
        delete_point_object(&mut model, policy, id, &binding()).unwrap();
        assert!(model.export_table.get(id).is_err());
    }

    #[test]
    fn delete_is_disabled_by_default() {
        let mut model = device();
        let enabled = BacnetObjectLifecyclePolicy {
            create_enabled: true,
            delete_enabled: false,
        };
        let id = create_point_object(
            &mut model,
            enabled,
            create_request(BacnetExportObjectType::AnalogValue, 2),
        )
        .unwrap();
        assert_eq!(
            delete_point_object(
                &mut model,
                BacnetObjectLifecyclePolicy::default(),
                id,
                &binding()
            ),
            Err(BacnetObjectLifecycleError::DeleteDisabled)
        );
        assert!(model.export_table.get(id).is_ok());
    }
}
