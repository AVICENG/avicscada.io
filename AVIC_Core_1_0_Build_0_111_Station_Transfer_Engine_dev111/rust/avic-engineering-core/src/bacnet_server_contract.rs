//! Niagara-derived BACnet Server export model.
//!
//! Reference surface extracted from Niagara 4.7 bacnet-rt/bacnet-wb:
//! BBacnetServerLayer, BBacnetExportFolder, BBacnetExportTable,
//! BBacnetObjectHandler, BBacnetObjectCreator/Deletor,
//! BBacnetCovWorker and BWritableSlotsEditor.
//!
//! This is an AVIC-native Rust engineering contract, not copied Niagara Java.
//! Rust owns export identity, point binding, authorization and command audit.
//! The BACnet C Worker owns APDU encoding/decoding and network I/O only.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const BACNET_MAX_OBJECT_INSTANCE: u32 = 4_194_302;
pub const BACNET_PRIORITY_LEVELS: usize = 16;
pub const BACNET_SERVER_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetObjectId {
    pub object_type: u16,
    pub instance: u32,
}

impl BacnetObjectId {
    pub fn validate(self) -> Result<(), BacnetServerError> {
        if self.instance > BACNET_MAX_OBJECT_INSTANCE {
            return Err(BacnetServerError::ObjectInstanceOutOfRange);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetExportObjectType {
    AnalogInput,
    AnalogOutput,
    AnalogValue,
    BinaryInput,
    BinaryOutput,
    BinaryValue,
    MultiStateInput,
    MultiStateOutput,
    MultiStateValue,
    CharacterStringValue,
    IntegerValue,
    PositiveIntegerValue,
}

impl BacnetExportObjectType {
    /// BACnet protocol object type enumeration values (ASHRAE 135).
    pub const fn protocol_id(self) -> u16 {
        match self {
            Self::AnalogInput => 0,
            Self::AnalogOutput => 1,
            Self::AnalogValue => 2,
            Self::BinaryInput => 3,
            Self::BinaryOutput => 4,
            Self::BinaryValue => 5,
            Self::MultiStateInput => 13,
            Self::MultiStateOutput => 14,
            Self::MultiStateValue => 19,
            Self::CharacterStringValue => 40,
            Self::IntegerValue => 45,
            Self::PositiveIntegerValue => 48,
        }
    }

    pub const fn is_commandable(self) -> bool {
        matches!(
            self,
            Self::AnalogOutput
                | Self::AnalogValue
                | Self::BinaryOutput
                | Self::BinaryValue
                | Self::MultiStateOutput
                | Self::MultiStateValue
                | Self::CharacterStringValue
                | Self::IntegerValue
                | Self::PositiveIntegerValue
        )
    }

    const fn value_kind(self) -> BacnetValueKind {
        match self {
            Self::AnalogInput | Self::AnalogOutput | Self::AnalogValue => BacnetValueKind::Real,
            Self::BinaryInput | Self::BinaryOutput | Self::BinaryValue => BacnetValueKind::Boolean,
            Self::MultiStateInput
            | Self::MultiStateOutput
            | Self::MultiStateValue
            | Self::PositiveIntegerValue => BacnetValueKind::Unsigned,
            Self::CharacterStringValue => BacnetValueKind::Text,
            Self::IntegerValue => BacnetValueKind::Signed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BacnetValueKind {
    Real,
    Boolean,
    Unsigned,
    Signed,
    Text,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetServerValue {
    Null,
    Real(f64),
    Boolean(bool),
    Unsigned(u32),
    Signed(i32),
    Text(String),
}

impl BacnetServerValue {
    fn kind(&self) -> Option<BacnetValueKind> {
        match self {
            Self::Null => None,
            Self::Real(_) => Some(BacnetValueKind::Real),
            Self::Boolean(_) => Some(BacnetValueKind::Boolean),
            Self::Unsigned(_) => Some(BacnetValueKind::Unsigned),
            Self::Signed(_) => Some(BacnetValueKind::Signed),
            Self::Text(_) => Some(BacnetValueKind::Text),
        }
    }

    fn validate_finite(&self) -> Result<(), BacnetServerError> {
        if matches!(self, Self::Real(value) if !value.is_finite()) {
            return Err(BacnetServerError::NonFiniteReal);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPriority(pub u8);

impl BacnetPriority {
    pub fn validate(self) -> Result<(), BacnetServerError> {
        if !(1..=BACNET_PRIORITY_LEVELS as u8).contains(&self.0) {
            return Err(BacnetServerError::InvalidPriority);
        }
        Ok(())
    }
}

/// A point binding is stable across display-name changes and tree moves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointBinding {
    pub station_id: String,
    pub point_id: String,
    pub generation: u64,
}

impl BacnetPointBinding {
    fn validate(&self) -> Result<(), BacnetServerError> {
        if !valid_id(&self.station_id) || !valid_id(&self.point_id) || self.generation == 0 {
            return Err(BacnetServerError::InvalidPointBinding);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetExportObject {
    pub id: BacnetObjectId,
    pub object_type: BacnetExportObjectType,
    pub object_name: String,
    pub description: String,
    pub point: BacnetPointBinding,
    /// Optional Niagara BacnetExportFolder stable ID.
    #[serde(default)]
    pub folder_id: Option<String>,
    pub units: Option<u16>,
    pub relinquish_default: BacnetServerValue,
    /// BACnet Priority_Array is 1-based on the wire; the model is zero-based.
    pub priority_array: [BacnetServerValue; BACNET_PRIORITY_LEVELS],
    pub out_of_service: bool,
    pub present_value: BacnetServerValue,
    /// Monotonic revision used by the COV publisher to detect value changes.
    pub value_revision: u64,
}

impl BacnetExportObject {
    /// Niagara's stable tree slot convention; Object_Name remains independent.
    pub fn descriptor_slot_name(&self) -> String {
        let type_name = match self.object_type {
            BacnetExportObjectType::AnalogInput => "analogInput",
            BacnetExportObjectType::AnalogOutput => "analogOutput",
            BacnetExportObjectType::AnalogValue => "analogValue",
            BacnetExportObjectType::BinaryInput => "binaryInput",
            BacnetExportObjectType::BinaryOutput => "binaryOutput",
            BacnetExportObjectType::BinaryValue => "binaryValue",
            BacnetExportObjectType::MultiStateInput => "multiStateInput",
            BacnetExportObjectType::MultiStateOutput => "multiStateOutput",
            BacnetExportObjectType::MultiStateValue => "multiStateValue",
            BacnetExportObjectType::CharacterStringValue => "characterStringValue",
            BacnetExportObjectType::IntegerValue => "integerValue",
            BacnetExportObjectType::PositiveIntegerValue => "positiveIntegerValue",
        };
        format!("{type_name}_{}", self.id.instance)
    }

    pub fn new(
        id: BacnetObjectId,
        object_type: BacnetExportObjectType,
        object_name: String,
        point: BacnetPointBinding,
        initial_value: BacnetServerValue,
    ) -> Result<Self, BacnetServerError> {
        let object = Self {
            id,
            object_type,
            object_name,
            description: String::new(),
            point,
            folder_id: None,
            units: None,
            relinquish_default: initial_value.clone(),
            priority_array: std::array::from_fn(|_| BacnetServerValue::Null),
            out_of_service: false,
            present_value: initial_value,
            value_revision: 1,
        };
        object.validate()?;
        Ok(object)
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        self.id.validate()?;
        self.point.validate()?;
        if self
            .folder_id
            .as_ref()
            .is_some_and(|folder_id| !valid_id(folder_id))
        {
            return Err(BacnetServerError::InvalidFolderId);
        }
        if self.id.object_type != self.object_type.protocol_id() {
            return Err(BacnetServerError::ObjectTypeMismatch);
        }
        if self.object_name.trim().is_empty() || self.object_name.len() > 255 {
            return Err(BacnetServerError::InvalidObjectName);
        }
        self.relinquish_default.validate_finite()?;
        self.present_value.validate_finite()?;
        if self.relinquish_default.kind() != Some(self.object_type.value_kind())
            || self.present_value.kind() != Some(self.object_type.value_kind())
        {
            return Err(BacnetServerError::ValueTypeMismatch);
        }
        if self.object_type.is_commandable() {
            for value in &self.priority_array {
                value.validate_finite()?;
                if value
                    .kind()
                    .is_some_and(|kind| kind != self.object_type.value_kind())
                {
                    return Err(BacnetServerError::ValueTypeMismatch);
                }
            }
        } else if self
            .priority_array
            .iter()
            .any(|value| !matches!(value, BacnetServerValue::Null))
        {
            return Err(BacnetServerError::PriorityArrayNotSupported);
        }
        if self.value_revision == 0 {
            return Err(BacnetServerError::InvalidRevision);
        }
        Ok(())
    }

    /// Apply a WriteProperty Present_Value operation. Null relinquishes the
    /// selected priority; the highest active priority (lowest slot number)
    /// wins, falling back to Relinquish_Default.
    pub fn write_present_value(
        &mut self,
        value: BacnetServerValue,
        priority: BacnetPriority,
    ) -> Result<BacnetWriteOutcome, BacnetServerError> {
        if !self.object_type.is_commandable() {
            return Err(BacnetServerError::PropertyNotWritable);
        }
        priority.validate()?;
        value.validate_finite()?;
        if value
            .kind()
            .is_some_and(|kind| kind != self.object_type.value_kind())
        {
            return Err(BacnetServerError::ValueTypeMismatch);
        }

        let slot = usize::from(priority.0 - 1);
        let previous = self.present_value.clone();
        let mut next_priority_array = self.priority_array.clone();
        next_priority_array[slot] = value;
        let resolved = next_priority_array
            .iter()
            .find(|candidate| !matches!(candidate, BacnetServerValue::Null))
            .cloned()
            .unwrap_or_else(|| self.relinquish_default.clone());
        let changed = resolved != previous;
        let next_revision = if changed {
            Some(
                self.value_revision
                    .checked_add(1)
                    .ok_or(BacnetServerError::RevisionExhausted)?,
            )
        } else {
            None
        };

        // Commit the priority slot and effective value atomically after every
        // validation (including revision overflow) has succeeded.
        self.priority_array = next_priority_array;
        if let Some(revision) = next_revision {
            self.present_value = resolved;
            self.value_revision = revision;
        }
        Ok(BacnetWriteOutcome {
            changed,
            present_value: self.present_value.clone(),
            value_revision: self.value_revision,
            active_priority: self.active_priority(),
        })
    }

    pub fn active_priority(&self) -> Option<BacnetPriority> {
        self.priority_array
            .iter()
            .position(|value| !matches!(value, BacnetServerValue::Null))
            .map(|index| BacnetPriority((index + 1) as u8))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetWriteOutcome {
    pub changed: bool,
    pub present_value: BacnetServerValue,
    pub value_revision: u64,
    pub active_priority: Option<BacnetPriority>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetExportTable {
    pub schema_version: u16,
    pub objects: BTreeMap<String, BacnetExportObject>,
}

impl Default for BacnetExportTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_SERVER_SCHEMA_VERSION,
            objects: BTreeMap::new(),
        }
    }
}

impl BacnetExportTable {
    pub fn insert(&mut self, object: BacnetExportObject) -> Result<(), BacnetServerError> {
        object.validate()?;
        let key = object_key(object.id);
        if self.objects.contains_key(&key) {
            return Err(BacnetServerError::DuplicateObjectId);
        }
        if self
            .objects
            .values()
            .any(|existing| existing.object_name == object.object_name)
        {
            return Err(BacnetServerError::DuplicateObjectName);
        }
        self.objects.insert(key, object);
        Ok(())
    }

    pub fn remove(&mut self, id: BacnetObjectId) -> Result<BacnetExportObject, BacnetServerError> {
        self.objects
            .remove(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn get(&self, id: BacnetObjectId) -> Result<&BacnetExportObject, BacnetServerError> {
        self.objects
            .get(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn get_mut(
        &mut self,
        id: BacnetObjectId,
    ) -> Result<&mut BacnetExportObject, BacnetServerError> {
        self.objects
            .get_mut(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        if self.schema_version != BACNET_SERVER_SCHEMA_VERSION {
            return Err(BacnetServerError::UnsupportedSchemaVersion);
        }
        let mut names = BTreeSet::new();
        for (key, object) in &self.objects {
            object.validate()?;
            if key != &object_key(object.id) {
                return Err(BacnetServerError::ObjectKeyMismatch);
            }
            if !names.insert(object.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
        }
        Ok(())
    }
}

/// Non-point objects published by Niagara's BACnet Server object managers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetServerAuxObjectType {
    Calendar,
    EventEnrollment,
    NotificationClass,
    Schedule,
    TrendLog,
    TrendLogMultiple,
}

impl BacnetServerAuxObjectType {
    pub const fn protocol_id(self) -> u16 {
        match self {
            Self::Calendar => 6,
            Self::EventEnrollment => 9,
            Self::NotificationClass => 15,
            Self::Schedule => 17,
            Self::TrendLog => 20,
            Self::TrendLogMultiple => 27,
        }
    }
}

/// Stable Station component reference for schedules, logs and event objects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerComponentBinding {
    pub station_id: String,
    pub component_id: String,
    pub generation: u64,
}

impl BacnetServerComponentBinding {
    fn validate(&self) -> Result<(), BacnetServerError> {
        if !valid_id(&self.station_id) || !valid_id(&self.component_id) || self.generation == 0 {
            return Err(BacnetServerError::InvalidComponentBinding);
        }
        Ok(())
    }
}

/// Niagara BBacnetSchedule, BBacnetTrendLog, BBacnetTrendLogMultiple,
/// BBacnetNotificationClass and BBacnetEventEnrollment registry entry.
/// Detailed protocol properties remain owned by their typed Station component.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerAuxObject {
    pub id: BacnetObjectId,
    pub object_type: BacnetServerAuxObjectType,
    pub object_name: String,
    pub description: String,
    pub component: BacnetServerComponentBinding,
    /// Optional Niagara BacnetExportFolder stable ID.
    #[serde(default)]
    pub folder_id: Option<String>,
    pub property_revision: u64,
}

impl BacnetServerAuxObject {
    /// Niagara's stable descriptor slot name, separate from BACnet Object_Name.
    pub fn descriptor_slot_name(&self) -> String {
        let type_name = match self.object_type {
            BacnetServerAuxObjectType::Calendar => "calendar",
            BacnetServerAuxObjectType::EventEnrollment => "eventEnrollment",
            BacnetServerAuxObjectType::NotificationClass => "notificationClass",
            BacnetServerAuxObjectType::Schedule => "schedule",
            BacnetServerAuxObjectType::TrendLog => "trendLog",
            BacnetServerAuxObjectType::TrendLogMultiple => "trendLogMultiple",
        };
        format!("{type_name}_{}", self.id.instance)
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        self.id.validate()?;
        self.component.validate()?;
        if self
            .folder_id
            .as_ref()
            .is_some_and(|folder_id| !valid_id(folder_id))
        {
            return Err(BacnetServerError::InvalidFolderId);
        }
        if self.id.object_type != self.object_type.protocol_id() {
            return Err(BacnetServerError::ObjectTypeMismatch);
        }
        if self.object_name.trim().is_empty() || self.object_name.len() > 255 {
            return Err(BacnetServerError::InvalidObjectName);
        }
        if self.property_revision == 0 {
            return Err(BacnetServerError::InvalidRevision);
        }
        Ok(())
    }
}

/// Niagara BacnetExportFolder: a named grouping node for server descriptors.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerExportFolder {
    pub folder_id: String,
    pub display_name: String,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
}

impl BacnetServerExportFolder {
    fn validate(&self) -> Result<(), BacnetServerError> {
        if !valid_id(&self.folder_id)
            || self.display_name.trim().is_empty()
            || self.display_name.len() > 255
            || self
                .parent_folder_id
                .as_ref()
                .is_some_and(|parent| !valid_id(parent) || parent == &self.folder_id)
        {
            return Err(BacnetServerError::InvalidFolderId);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerExportFolderTable {
    #[serde(default)]
    pub folders: BTreeMap<String, BacnetServerExportFolder>,
}

impl BacnetServerExportFolderTable {
    pub fn insert(&mut self, folder: BacnetServerExportFolder) -> Result<(), BacnetServerError> {
        folder.validate()?;
        if self.folders.contains_key(&folder.folder_id) {
            return Err(BacnetServerError::DuplicateFolderId);
        }
        if self.folders.values().any(|existing| {
            existing.parent_folder_id == folder.parent_folder_id
                && existing.display_name == folder.display_name
        }) {
            return Err(BacnetServerError::DuplicateFolderName);
        }
        let mut candidate = self.clone();
        candidate.folders.insert(folder.folder_id.clone(), folder);
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        for (key, folder) in &self.folders {
            folder.validate()?;
            if key != &folder.folder_id {
                return Err(BacnetServerError::InvalidFolderId);
            }
            if let Some(parent) = &folder.parent_folder_id {
                if !self.folders.contains_key(parent) {
                    return Err(BacnetServerError::UnknownParentFolder);
                }
            }
            let mut visited = BTreeSet::new();
            let mut cursor = Some(folder.folder_id.as_str());
            while let Some(folder_id) = cursor {
                if !visited.insert(folder_id) {
                    return Err(BacnetServerError::FolderCycle);
                }
                cursor = self
                    .folders
                    .get(folder_id)
                    .and_then(|item| item.parent_folder_id.as_deref());
            }
        }
        Ok(())
    }

    fn remove(&mut self, folder_id: &str) -> Result<BacnetServerExportFolder, BacnetServerError> {
        if self
            .folders
            .values()
            .any(|folder| folder.parent_folder_id.as_deref() == Some(folder_id))
        {
            return Err(BacnetServerError::FolderNotEmpty);
        }
        self.folders
            .remove(folder_id)
            .ok_or(BacnetServerError::UnknownFolder)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerAuxObjectTable {
    pub schema_version: u16,
    #[serde(default)]
    pub objects: BTreeMap<String, BacnetServerAuxObject>,
}

impl Default for BacnetServerAuxObjectTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_SERVER_SCHEMA_VERSION,
            objects: BTreeMap::new(),
        }
    }
}

impl BacnetServerAuxObjectTable {
    pub fn insert(&mut self, object: BacnetServerAuxObject) -> Result<(), BacnetServerError> {
        object.validate()?;
        let key = object_key(object.id);
        if self.objects.contains_key(&key) {
            return Err(BacnetServerError::DuplicateObjectId);
        }
        if self
            .objects
            .values()
            .any(|existing| existing.object_name == object.object_name)
        {
            return Err(BacnetServerError::DuplicateObjectName);
        }
        self.objects.insert(key, object);
        Ok(())
    }

    pub fn remove(
        &mut self,
        id: BacnetObjectId,
    ) -> Result<BacnetServerAuxObject, BacnetServerError> {
        self.objects
            .remove(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn get(&self, id: BacnetObjectId) -> Result<&BacnetServerAuxObject, BacnetServerError> {
        self.objects
            .get(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn get_mut(
        &mut self,
        id: BacnetObjectId,
    ) -> Result<&mut BacnetServerAuxObject, BacnetServerError> {
        self.objects
            .get_mut(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        if self.schema_version != BACNET_SERVER_SCHEMA_VERSION {
            return Err(BacnetServerError::UnsupportedSchemaVersion);
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for (key, object) in &self.objects {
            object.validate()?;
            if key != &object_key(object.id) {
                return Err(BacnetServerError::ObjectKeyMismatch);
            }
            if !ids.insert(object.id) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
            if !names.insert(object.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
        }
        Ok(())
    }
}

/// File access mode from the BACnet File object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetServerFileAccessMethod {
    Stream,
    Record,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerFileBinding {
    pub station_id: String,
    pub file_id: String,
    pub generation: u64,
}

impl BacnetServerFileBinding {
    fn validate(&self) -> Result<(), BacnetServerError> {
        if !valid_id(&self.station_id) || !valid_id(&self.file_id) || self.generation == 0 {
            return Err(BacnetServerError::InvalidFileBinding);
        }
        Ok(())
    }
}

/// Niagara BBacnetFileDescriptor: exports one Station file as BACnet File (10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerFileDescriptor {
    pub id: BacnetObjectId,
    pub object_name: String,
    pub description: String,
    /// BACnet File_Type property (43).
    pub file_type: String,
    /// BACnet Archive property (13).
    pub archive: bool,
    /// BACnet Modification_Date property (71).
    pub modification_date: crate::bacnet_server_calendar::BacnetCalendarDate,
    /// Time component carried inside BACnet Modification_Date (71); not a separate property.
    pub modification_time: crate::bacnet_server_calendar::BacnetTime,
    pub file: BacnetServerFileBinding,
    pub access_method: BacnetServerFileAccessMethod,
    pub read_only: bool,
    pub file_size: u64,
    pub content_revision: u64,
    #[serde(default)]
    pub folder_id: Option<String>,
}

impl BacnetServerFileDescriptor {
    pub fn descriptor_slot_name(&self) -> String {
        format!("file_{}", self.id.instance)
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        self.id.validate()?;
        self.file.validate()?;
        if self.id.object_type != 10 {
            return Err(BacnetServerError::ObjectTypeMismatch);
        }
        if self.object_name.trim().is_empty() || self.object_name.len() > 255 {
            return Err(BacnetServerError::InvalidObjectName);
        }
        if self.file_type.trim().is_empty() || self.file_type.len() > 255 {
            return Err(BacnetServerError::InvalidFileDescriptor);
        }
        self.modification_date
            .validate()
            .map_err(|_| BacnetServerError::InvalidFileDescriptor)?;
        self.modification_time
            .validate()
            .map_err(|_| BacnetServerError::InvalidFileDescriptor)?;
        if self.content_revision == 0 {
            return Err(BacnetServerError::InvalidRevision);
        }
        if self
            .folder_id
            .as_ref()
            .is_some_and(|folder_id| !valid_id(folder_id))
        {
            return Err(BacnetServerError::InvalidFolderId);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerFileDescriptorTable {
    pub schema_version: u16,
    #[serde(default)]
    pub objects: BTreeMap<String, BacnetServerFileDescriptor>,
}

impl Default for BacnetServerFileDescriptorTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_SERVER_SCHEMA_VERSION,
            objects: BTreeMap::new(),
        }
    }
}

impl BacnetServerFileDescriptorTable {
    pub fn insert(
        &mut self,
        descriptor: BacnetServerFileDescriptor,
    ) -> Result<(), BacnetServerError> {
        descriptor.validate()?;
        let key = object_key(descriptor.id);
        if self.objects.contains_key(&key) {
            return Err(BacnetServerError::DuplicateObjectId);
        }
        if self
            .objects
            .values()
            .any(|existing| existing.object_name == descriptor.object_name)
        {
            return Err(BacnetServerError::DuplicateObjectName);
        }
        self.objects.insert(key, descriptor);
        Ok(())
    }

    pub fn remove(
        &mut self,
        id: BacnetObjectId,
    ) -> Result<BacnetServerFileDescriptor, BacnetServerError> {
        self.objects
            .remove(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn get(
        &self,
        id: BacnetObjectId,
    ) -> Result<&BacnetServerFileDescriptor, BacnetServerError> {
        self.objects
            .get(&object_key(id))
            .ok_or(BacnetServerError::UnknownObject)
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        if self.schema_version != BACNET_SERVER_SCHEMA_VERSION {
            return Err(BacnetServerError::UnsupportedSchemaVersion);
        }
        let mut names = BTreeSet::new();
        for (key, descriptor) in &self.objects {
            descriptor.validate()?;
            if key != &object_key(descriptor.id) {
                return Err(BacnetServerError::ObjectKeyMismatch);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetSegmentationSupport {
    None,
    Transmit,
    Receive,
    Both,
}

/// BACnet Device Object identity and the exported Station object database.
/// Device Object itself is synthesized and is not duplicated in the export table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerDevice {
    pub device_instance: u32,
    pub object_name: String,
    pub vendor_identifier: u16,
    pub vendor_name: String,
    pub model_name: String,
    pub firmware_revision: String,
    pub application_software_version: String,
    pub protocol_revision: u8,
    pub max_apdu_length_accepted: u16,
    pub segmentation_supported: BacnetSegmentationSupport,
    pub export_table: BacnetExportTable,
    /// Schedule, Calendar, Trend Log and event objects from Niagara server managers.
    #[serde(default)]
    pub auxiliary_objects: BacnetServerAuxObjectTable,
    /// Niagara Export Table folder hierarchy, separate from BACnet object IDs.
    #[serde(default)]
    pub export_folders: BacnetServerExportFolderTable,
    /// Separate from component/history descriptors, matching Niagara File Export Manager.
    #[serde(default)]
    pub file_descriptors: BacnetServerFileDescriptorTable,
    /// Typed Notification Class descriptors, separate from auxiliary object stubs.
    #[serde(default)]
    pub notification_classes: crate::bacnet_server_events::BacnetNotificationClassTable,
    /// Typed Event Enrollment descriptors with Notification Class references.
    #[serde(default)]
    pub event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable,
    /// Typed Calendar object descriptors and BACnet CalendarEntry date lists.
    #[serde(default)]
    pub calendars: crate::bacnet_server_calendar::BacnetCalendarTable,
    /// Typed Niagara BACnet Schedule export descriptors and programs.
    #[serde(default)]
    pub schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable,
    /// Niagara Log Export descriptors for TrendLog and TrendLogMultiple objects.
    #[serde(default)]
    pub history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable,
}

impl BacnetServerDevice {
    pub fn remove_calendar(
        &mut self,
        instance: u32,
    ) -> Result<crate::bacnet_server_calendar::BacnetCalendarDescriptor, BacnetServerError> {
        self.calendars
            .remove(instance)
            .map_err(|_| BacnetServerError::UnknownCalendar)
    }

    pub fn remove_schedule_export(
        &mut self,
        instance: u32,
    ) -> Result<crate::bacnet_server_resources::BacnetScheduleExportDescriptor, BacnetServerError>
    {
        self.schedule_exports
            .remove(instance)
            .map_err(|_| BacnetServerError::UnknownScheduleExport)
    }

    pub fn remove_history_export(
        &mut self,
        kind: crate::bacnet_server_resources::BacnetTrendLogKind,
        instance: u32,
    ) -> Result<crate::bacnet_server_resources::BacnetHistoryExportDescriptor, BacnetServerError>
    {
        self.history_exports
            .remove(kind, instance)
            .map_err(|_| BacnetServerError::UnknownHistoryExport)
    }

    pub fn remove_event_enrollment(
        &mut self,
        instance: u32,
    ) -> Result<crate::bacnet_server_events::BacnetEventEnrollmentDescriptor, BacnetServerError>
    {
        self.event_enrollments
            .remove(instance)
            .map_err(|_| BacnetServerError::UnknownEventEnrollment)
    }

    pub fn remove_notification_class(
        &mut self,
        instance: u32,
    ) -> Result<crate::bacnet_server_events::BacnetNotificationClassDescriptor, BacnetServerError>
    {
        self.event_enrollments
            .ensure_notification_class_unused(instance)
            .map_err(|_| BacnetServerError::NotificationClassInUse)?;
        self.notification_classes
            .remove(instance)
            .map_err(|_| BacnetServerError::UnknownNotificationClass)
    }

    pub fn remove_export_folder(
        &mut self,
        folder_id: &str,
    ) -> Result<BacnetServerExportFolder, BacnetServerError> {
        if self
            .export_table
            .objects
            .values()
            .any(|object| object.folder_id.as_deref() == Some(folder_id))
            || self
                .auxiliary_objects
                .objects
                .values()
                .any(|object| object.folder_id.as_deref() == Some(folder_id))
            || self
                .file_descriptors
                .objects
                .values()
                .any(|descriptor| descriptor.folder_id.as_deref() == Some(folder_id))
            || self
                .notification_classes
                .descriptors
                .values()
                .any(|descriptor| descriptor.folder_id.as_deref() == Some(folder_id))
            || self
                .event_enrollments
                .descriptors
                .values()
                .any(|descriptor| descriptor.folder_id.as_deref() == Some(folder_id))
            || self
                .calendars
                .descriptors
                .values()
                .any(|descriptor| descriptor.folder_id.as_deref() == Some(folder_id))
            || self
                .schedule_exports
                .descriptors
                .values()
                .any(|descriptor| descriptor.folder_id.as_deref() == Some(folder_id))
            || self
                .history_exports
                .descriptors
                .values()
                .any(|descriptor| descriptor.folder_id.as_deref() == Some(folder_id))
        {
            return Err(BacnetServerError::FolderNotEmpty);
        }
        self.export_folders.remove(folder_id)
    }

    pub fn validate(&self) -> Result<(), BacnetServerError> {
        if self.device_instance > BACNET_MAX_OBJECT_INSTANCE {
            return Err(BacnetServerError::ObjectInstanceOutOfRange);
        }
        if self.object_name.trim().is_empty()
            || self.object_name.len() > 255
            || self.vendor_name.trim().is_empty()
            || self.model_name.trim().is_empty()
            || self.max_apdu_length_accepted < 50
        {
            return Err(BacnetServerError::InvalidDeviceObject);
        }
        self.export_table.validate()?;
        self.auxiliary_objects.validate()?;
        self.export_folders.validate()?;
        self.file_descriptors.validate()?;
        self.notification_classes
            .validate()
            .map_err(|_| BacnetServerError::InvalidNotificationClass)?;
        self.event_enrollments
            .validate(&self.notification_classes)
            .map_err(|_| BacnetServerError::InvalidEventEnrollment)?;
        self.calendars
            .validate()
            .map_err(|_| BacnetServerError::InvalidCalendar)?;
        self.schedule_exports
            .validate()
            .map_err(|_| BacnetServerError::InvalidScheduleExports)?;
        self.history_exports
            .validate()
            .map_err(|_| BacnetServerError::InvalidHistoryExports)?;
        let mut names = BTreeSet::new();
        names.insert(self.object_name.as_str());
        for object in self.export_table.objects.values() {
            if object
                .folder_id
                .as_ref()
                .is_some_and(|folder_id| !self.export_folders.folders.contains_key(folder_id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(object.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
        }
        let mut ids = BTreeSet::new();
        ids.insert(BacnetObjectId {
            object_type: 8,
            instance: self.device_instance,
        });
        for object in self.export_table.objects.values() {
            if !ids.insert(object.id) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        for object in self.auxiliary_objects.objects.values() {
            if object
                .folder_id
                .as_ref()
                .is_some_and(|folder_id| !self.export_folders.folders.contains_key(folder_id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(object.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
            if !ids.insert(object.id) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        for descriptor in self.file_descriptors.objects.values() {
            if descriptor
                .folder_id
                .as_ref()
                .is_some_and(|folder_id| !self.export_folders.folders.contains_key(folder_id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
            if !ids.insert(descriptor.id) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        for descriptor in self.notification_classes.descriptors.values() {
            if descriptor
                .folder_id
                .as_ref()
                .is_some_and(|id| !self.export_folders.folders.contains_key(id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
            if !ids.insert(descriptor.id) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        for descriptor in self.event_enrollments.descriptors.values() {
            if descriptor
                .folder_id
                .as_ref()
                .is_some_and(|id| !self.export_folders.folders.contains_key(id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
            if !ids.insert(descriptor.id) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        for descriptor in self.calendars.descriptors.values() {
            if descriptor
                .folder_id
                .as_ref()
                .is_some_and(|id| !self.export_folders.folders.contains_key(id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
            if !ids.insert(descriptor.id) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        for descriptor in self.schedule_exports.descriptors.values() {
            if descriptor
                .folder_id
                .as_ref()
                .is_some_and(|id| !self.export_folders.folders.contains_key(id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
            if !ids.insert(BacnetObjectId {
                object_type: 17,
                instance: descriptor.object_instance,
            }) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        for descriptor in self.history_exports.descriptors.values() {
            if descriptor
                .folder_id
                .as_ref()
                .is_some_and(|id| !self.export_folders.folders.contains_key(id))
            {
                return Err(BacnetServerError::UnknownFolder);
            }
            if !names.insert(descriptor.object_name.as_str()) {
                return Err(BacnetServerError::DuplicateObjectName);
            }
            if !ids.insert(BacnetObjectId {
                object_type: descriptor.log_kind.object_type_id(),
                instance: descriptor.object_instance,
            }) {
                return Err(BacnetServerError::DuplicateObjectId);
            }
        }
        Ok(())
    }

    /// Device Object is always first; the remaining Object_List entries are
    /// emitted in numeric (object type, instance) order, not string-key order.
    pub fn object_list(&self) -> Vec<BacnetObjectId> {
        let mut objects = self
            .export_table
            .objects
            .values()
            .map(|object| object.id)
            .chain(
                self.auxiliary_objects
                    .objects
                    .values()
                    .map(|object| object.id),
            )
            .chain(
                self.file_descriptors
                    .objects
                    .values()
                    .map(|descriptor| descriptor.id),
            )
            .chain(
                self.notification_classes
                    .descriptors
                    .values()
                    .map(|descriptor| descriptor.id),
            )
            .chain(
                self.event_enrollments
                    .descriptors
                    .values()
                    .map(|descriptor| descriptor.id),
            )
            .chain(
                self.calendars
                    .descriptors
                    .values()
                    .map(|descriptor| descriptor.id),
            )
            .chain(
                self.schedule_exports
                    .descriptors
                    .values()
                    .map(|descriptor| BacnetObjectId {
                        object_type: 17,
                        instance: descriptor.object_instance,
                    }),
            )
            .chain(
                self.history_exports
                    .descriptors
                    .values()
                    .map(|descriptor| BacnetObjectId {
                        object_type: descriptor.log_kind.object_type_id(),
                        instance: descriptor.object_instance,
                    }),
            )
            .collect::<Vec<_>>();
        objects.sort_unstable();
        let mut result = Vec::with_capacity(objects.len() + 1);
        result.push(BacnetObjectId {
            object_type: 8,
            instance: self.device_instance,
        });
        result.extend(objects);
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetServerError {
    ObjectInstanceOutOfRange,
    ObjectTypeMismatch,
    InvalidObjectName,
    InvalidPointBinding,
    NonFiniteReal,
    ValueTypeMismatch,
    InvalidPriority,
    PropertyNotWritable,
    PriorityArrayNotSupported,
    InvalidRevision,
    RevisionExhausted,
    DuplicateObjectId,
    DuplicateObjectName,
    UnknownObject,
    ObjectKeyMismatch,
    UnsupportedSchemaVersion,
    InvalidDeviceObject,
    InvalidComponentBinding,
    InvalidFileBinding,
    InvalidFileDescriptor,
    InvalidFolderId,
    DuplicateFolderId,
    DuplicateFolderName,
    UnknownFolder,
    UnknownParentFolder,
    FolderCycle,
    FolderNotEmpty,
    InvalidNotificationClass,
    InvalidEventEnrollment,
    NotificationClassInUse,
    UnknownNotificationClass,
    UnknownEventEnrollment,
    InvalidCalendar,
    UnknownCalendar,
    InvalidScheduleExports,
    InvalidHistoryExports,
    UnknownScheduleExport,
    UnknownHistoryExport,
}

fn object_key(id: BacnetObjectId) -> String {
    format!("{}:{}", id.object_type, id.instance)
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> BacnetPointBinding {
        BacnetPointBinding {
            station_id: "station-1".into(),
            point_id: "ahu.supply.temp".into(),
            generation: 1,
        }
    }

    fn analog_output(instance: u32) -> BacnetExportObject {
        BacnetExportObject::new(
            BacnetObjectId {
                object_type: 1,
                instance,
            },
            BacnetExportObjectType::AnalogOutput,
            format!("SupplyTemp{instance}"),
            binding(),
            BacnetServerValue::Real(18.0),
        )
        .unwrap()
    }

    #[test]
    fn calendar_is_a_distinct_device_object_list_member_and_deletes_by_instance() {
        let mut device = BacnetServerDevice {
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
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device
            .calendars
            .insert(crate::bacnet_server_calendar::BacnetCalendarDescriptor {
                id: BacnetObjectId {
                    object_type: 6,
                    instance: 9,
                },
                object_name: "PublicHolidays".into(),
                description: String::new(),
                component: BacnetServerComponentBinding {
                    station_id: "station-1".into(),
                    component_id: "calendar.public".into(),
                    generation: 1,
                },
                date_list: vec![crate::bacnet_server_calendar::BacnetCalendarEntry::Date {
                    date: crate::bacnet_server_calendar::BacnetCalendarDate {
                        year: 255,
                        month: 12,
                        day: 25,
                        weekday: 255,
                    },
                }],
                folder_id: None,
                revision: 1,
            })
            .unwrap();
        device
            .schedule_exports
            .insert(
                crate::bacnet_server_resources::BacnetScheduleExportDescriptor {
                    object_instance: 11,
                    object_name: "AHU-Weekly".into(),
                    description: String::new(),
                    source_mode:
                        crate::bacnet_server_resources::BacnetScheduleSourceMode::StationSchedule,
                    data_type: crate::bacnet_server_resources::BacnetScheduleDataType::Boolean,
                    binding: crate::bacnet_server_resources::BacnetScheduleBinding {
                        station_id: "station-1".into(),
                        schedule_id: "ahu.weekly".into(),
                        generation: 1,
                    },
                    folder_id: None,
                    property_revision: 1,
                    program: None,
                    wire_program: None,
                },
            )
            .unwrap();
        device
            .history_exports
            .insert(
                crate::bacnet_server_resources::BacnetHistoryExportDescriptor {
                    object_instance: 12,
                    object_name: "AHU-Temperature-Log".into(),
                    description: String::new(),
                    log_kind: crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog,
                    record_mode:
                        crate::bacnet_server_resources::BacnetHistoryRecordMode::TimestampedValue,
                    histories: vec![crate::bacnet_server_resources::BacnetHistoryBinding {
                        station_id: "station-1".into(),
                        history_id: "ahu.supply.temp".into(),
                        generation: 1,
                    }],
                    buffer_size: 1000,
                    stop_when_full: false,
                    enable: true,
                    folder_id: None,
                    property_revision: 1,
                },
            )
            .unwrap();
        device.validate().unwrap();
        assert!(device.object_list().contains(&BacnetObjectId {
            object_type: 6,
            instance: 9
        }));
        assert!(device.object_list().contains(&BacnetObjectId {
            object_type: 17,
            instance: 11
        }));
        assert!(device.object_list().contains(&BacnetObjectId {
            object_type: 20,
            instance: 12
        }));
        assert_eq!(
            device.remove_schedule_export(11).unwrap().object_name,
            "AHU-Weekly"
        );
        assert_eq!(
            device
                .remove_history_export(
                    crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog,
                    12
                )
                .unwrap()
                .object_name,
            "AHU-Temperature-Log"
        );
        assert_eq!(
            device.remove_calendar(9).unwrap().object_name,
            "PublicHolidays"
        );
        assert!(!device.object_list().contains(&BacnetObjectId {
            object_type: 6,
            instance: 9
        }));
    }

    #[test]
    fn export_table_enforces_unique_object_id_and_name() {
        let mut table = BacnetExportTable::default();
        table.insert(analog_output(1)).unwrap();
        assert_eq!(
            table.insert(analog_output(1)),
            Err(BacnetServerError::DuplicateObjectId)
        );
        let mut duplicate_name = analog_output(2);
        duplicate_name.object_name = "SupplyTemp1".into();
        assert_eq!(
            table.insert(duplicate_name),
            Err(BacnetServerError::DuplicateObjectName)
        );
        table.validate().unwrap();
    }

    #[test]
    fn export_table_round_trips_through_station_json_storage() {
        let mut table = BacnetExportTable::default();
        table.insert(analog_output(7)).unwrap();
        let encoded = serde_json::to_string(&table).unwrap();
        let decoded: BacnetExportTable = serde_json::from_str(&encoded).unwrap();
        decoded.validate().unwrap();
        assert_eq!(
            decoded
                .get(BacnetObjectId {
                    object_type: 1,
                    instance: 7
                })
                .unwrap()
                .object_name,
            "SupplyTemp7"
        );
    }

    #[test]
    fn device_object_list_contains_device_and_numeric_sorted_exports() {
        let mut device = BacnetServerDevice {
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
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device.export_table.insert(analog_output(10)).unwrap();
        device.export_table.insert(analog_output(2)).unwrap();
        device
            .notification_classes
            .insert(
                crate::bacnet_server_events::BacnetNotificationClassDescriptor {
                    id: BacnetObjectId {
                        object_type: 15,
                        instance: 1,
                    },
                    object_name: "AHU-Notification".into(),
                    description: String::new(),
                    component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                        station_id: "station-1".into(),
                        component_id: "ahu.notification".into(),
                        generation: 1,
                    },
                    priorities: [1, 2, 3],
                    ack_required_mask: 1,
                    recipients: Vec::new(),
                    folder_id: None,
                    revision: 1,
                },
            )
            .unwrap();
        device
            .event_enrollments
            .insert(
                crate::bacnet_server_events::BacnetEventEnrollmentDescriptor {
                    id: BacnetObjectId {
                        object_type: 9,
                        instance: 1,
                    },
                    object_name: "AHU-Event".into(),
                    description: String::new(),
                    component: crate::bacnet_server_contract::BacnetServerComponentBinding {
                        station_id: "station-1".into(),
                        component_id: "ahu.event".into(),
                        generation: 1,
                    },
                    monitored_object: BacnetObjectId {
                        object_type: 1,
                        instance: 2,
                    },
                    monitored_property: crate::bacnet_server_events::BacnetEventPropertyReference {
                        property_identifier: 85,
                        array_index: None,
                    },
                    event_type: crate::bacnet_server_events::BacnetEventType::ChangeOfValue,
                    event_parameters:
                        crate::bacnet_server_events::BacnetEventParameters::ChangeOfValue {
                            time_delay_seconds: 0,
                            increment: 0.5,
                        },
                    notification_class: BacnetObjectId {
                        object_type: 15,
                        instance: 1,
                    },
                    notify_type: crate::bacnet_server_events::BacnetNotifyType::Alarm,
                    event_detection_enable: true,
                    event_enable_mask: 7,
                    folder_id: None,
                    revision: 1,
                },
                &device.notification_classes,
            )
            .unwrap();
        device.validate().unwrap();
        assert_eq!(
            device.object_list(),
            vec![
                BacnetObjectId {
                    object_type: 8,
                    instance: 1234
                },
                BacnetObjectId {
                    object_type: 1,
                    instance: 2
                },
                BacnetObjectId {
                    object_type: 1,
                    instance: 10
                },
                BacnetObjectId {
                    object_type: 9,
                    instance: 1
                },
                BacnetObjectId {
                    object_type: 15,
                    instance: 1
                },
            ]
        );
        assert_eq!(
            device.remove_notification_class(1),
            Err(BacnetServerError::NotificationClassInUse)
        );
        device.remove_event_enrollment(1).unwrap();
        device.remove_notification_class(1).unwrap();
        device.validate().unwrap();
    }

    fn schedule_aux_object(instance: u32) -> BacnetServerAuxObject {
        BacnetServerAuxObject {
            id: BacnetObjectId {
                object_type: BacnetServerAuxObjectType::Schedule.protocol_id(),
                instance,
            },
            object_type: BacnetServerAuxObjectType::Schedule,
            object_name: format!("AHU-Schedule-{instance}"),
            description: "Weekly occupancy schedule".into(),
            component: BacnetServerComponentBinding {
                station_id: "station-1".into(),
                component_id: format!("schedules.ahu.{instance}"),
                generation: 1,
            },
            folder_id: None,
            property_revision: 1,
        }
    }

    #[test]
    fn descriptor_slot_names_follow_niagara_type_instance_convention() {
        assert_eq!(analog_output(7).descriptor_slot_name(), "analogOutput_7");
        assert_eq!(schedule_aux_object(3).descriptor_slot_name(), "schedule_3");
        let mut history = schedule_aux_object(4);
        history.id.object_type = BacnetServerAuxObjectType::TrendLog.protocol_id();
        history.object_type = BacnetServerAuxObjectType::TrendLog;
        assert_eq!(history.descriptor_slot_name(), "trendLog_4");
    }

    #[test]
    fn niagara_integer_and_character_string_export_descriptors_are_typed_and_commandable() {
        let binding = BacnetPointBinding {
            station_id: "station-1".into(),
            point_id: "values.text".into(),
            generation: 1,
        };
        let mut text_object = BacnetExportObject::new(
            BacnetObjectId {
                object_type: 40,
                instance: 1,
            },
            BacnetExportObjectType::CharacterStringValue,
            "Mode-Text".into(),
            binding.clone(),
            BacnetServerValue::Text("Occupied".into()),
        )
        .unwrap();
        let outcome = text_object
            .write_present_value(
                BacnetServerValue::Text("Unoccupied".into()),
                BacnetPriority(8),
            )
            .unwrap();
        assert!(outcome.changed);
        assert_eq!(
            outcome.present_value,
            BacnetServerValue::Text("Unoccupied".into())
        );

        let mut integer_object = BacnetExportObject::new(
            BacnetObjectId {
                object_type: 45,
                instance: 2,
            },
            BacnetExportObjectType::IntegerValue,
            "Mode-Code".into(),
            binding,
            BacnetServerValue::Signed(-12),
        )
        .unwrap();
        assert!(
            integer_object
                .write_present_value(BacnetServerValue::Signed(7), BacnetPriority(4),)
                .unwrap()
                .changed
        );

        let positive = BacnetExportObject::new(
            BacnetObjectId {
                object_type: 48,
                instance: 3,
            },
            BacnetExportObjectType::PositiveIntegerValue,
            "Counter".into(),
            BacnetPointBinding {
                station_id: "station-1".into(),
                point_id: "values.counter".into(),
                generation: 1,
            },
            BacnetServerValue::Unsigned(0),
        )
        .unwrap();
        assert!(positive.object_type.is_commandable());
    }

    fn file_descriptor(instance: u32) -> BacnetServerFileDescriptor {
        BacnetServerFileDescriptor {
            id: BacnetObjectId {
                object_type: 10,
                instance,
            },
            object_name: format!("Station-Config-{instance}"),
            description: "Exported station configuration file".into(),
            file_type: "application/octet-stream".into(),
            archive: false,
            modification_date: crate::bacnet_server_calendar::BacnetCalendarDate {
                year: 126,
                month: 12,
                day: 19,
                weekday: 6,
            },
            modification_time: crate::bacnet_server_calendar::BacnetTime {
                hour: 12,
                minute: 0,
                second: 0,
                hundredths: 0,
            },
            file: BacnetServerFileBinding {
                station_id: "station-1".into(),
                file_id: format!("files.config.{instance}"),
                generation: 1,
            },
            access_method: BacnetServerFileAccessMethod::Stream,
            read_only: true,
            file_size: 4096,
            content_revision: 1,
            folder_id: None,
        }
    }

    #[test]
    fn file_descriptors_are_separate_from_point_and_history_descriptors() {
        let mut device = BacnetServerDevice {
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
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device.file_descriptors.insert(file_descriptor(5)).unwrap();
        device.validate().unwrap();
        assert_eq!(
            device.object_list(),
            vec![
                BacnetObjectId {
                    object_type: 8,
                    instance: 1234
                },
                BacnetObjectId {
                    object_type: 10,
                    instance: 5
                },
            ]
        );
        assert_eq!(
            device
                .file_descriptors
                .get(BacnetObjectId {
                    object_type: 10,
                    instance: 5
                })
                .unwrap()
                .descriptor_slot_name(),
            "file_5"
        );
    }

    #[test]
    fn file_descriptors_reject_wrong_object_type_and_stale_file_binding() {
        let mut descriptor = file_descriptor(1);
        descriptor.id.object_type = 9;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetServerError::ObjectTypeMismatch)
        );
        descriptor.id.object_type = 10;
        descriptor.file.generation = 0;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetServerError::InvalidFileBinding)
        );
    }

    #[test]
    fn auxiliary_niagara_object_types_match_bacnet_protocol_identifiers() {
        assert_eq!(BacnetServerAuxObjectType::Calendar.protocol_id(), 6);
        assert_eq!(BacnetServerAuxObjectType::EventEnrollment.protocol_id(), 9);
        assert_eq!(
            BacnetServerAuxObjectType::NotificationClass.protocol_id(),
            15
        );
        assert_eq!(BacnetServerAuxObjectType::Schedule.protocol_id(), 17);
        assert_eq!(BacnetServerAuxObjectType::TrendLog.protocol_id(), 20);
        assert_eq!(
            BacnetServerAuxObjectType::TrendLogMultiple.protocol_id(),
            27
        );
    }

    #[test]
    fn auxiliary_niagara_server_objects_join_device_object_list() {
        let mut device = BacnetServerDevice {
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
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device.export_table.insert(analog_output(10)).unwrap();
        device
            .auxiliary_objects
            .insert(schedule_aux_object(4))
            .unwrap();
        let mut trend = schedule_aux_object(2);
        trend.id = BacnetObjectId {
            object_type: BacnetServerAuxObjectType::TrendLog.protocol_id(),
            instance: 2,
        };
        trend.object_type = BacnetServerAuxObjectType::TrendLog;
        trend.object_name = "AHU-Supply-Temperature-History".into();
        device.auxiliary_objects.insert(trend).unwrap();
        device.validate().unwrap();
        assert_eq!(
            device.object_list(),
            vec![
                BacnetObjectId {
                    object_type: 8,
                    instance: 1234
                },
                BacnetObjectId {
                    object_type: 1,
                    instance: 10
                },
                BacnetObjectId {
                    object_type: 17,
                    instance: 4
                },
                BacnetObjectId {
                    object_type: 20,
                    instance: 2
                },
            ]
        );
    }

    #[test]
    fn auxiliary_object_creator_and_deletor_use_stable_object_identity() {
        let mut table = BacnetServerAuxObjectTable::default();
        let schedule = schedule_aux_object(9);
        let id = schedule.id;
        table.insert(schedule).unwrap();
        assert_eq!(table.get(id).unwrap().object_name, "AHU-Schedule-9");
        table.get_mut(id).unwrap().property_revision = 2;
        assert_eq!(table.get(id).unwrap().property_revision, 2);
        let removed = table.remove(id).unwrap();
        assert_eq!(removed.id, id);
        assert_eq!(table.get(id), Err(BacnetServerError::UnknownObject));
    }

    #[test]
    fn legacy_device_json_defaults_missing_auxiliary_registry() {
        let mut device = BacnetServerDevice {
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
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device.export_table.insert(analog_output(7)).unwrap();
        let mut legacy = serde_json::to_value(device).unwrap();
        legacy.as_object_mut().unwrap().remove("auxiliary_objects");
        let decoded: BacnetServerDevice = serde_json::from_value(legacy).unwrap();
        decoded.validate().unwrap();
        assert!(decoded.auxiliary_objects.objects.is_empty());
    }

    #[test]
    fn device_validation_rejects_cross_table_object_name_collisions() {
        let mut device = BacnetServerDevice {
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
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device.export_table.insert(analog_output(7)).unwrap();
        let mut schedule = schedule_aux_object(1);
        schedule.object_name = "SupplyTemp7".into();
        device.auxiliary_objects.insert(schedule).unwrap();
        assert_eq!(
            device.validate(),
            Err(BacnetServerError::DuplicateObjectName)
        );
    }

    #[test]
    fn export_folders_preserve_hierarchy_and_reject_cycles() {
        let mut folders = BacnetServerExportFolderTable::default();
        folders
            .insert(BacnetServerExportFolder {
                folder_id: "plant".into(),
                display_name: "Plant".into(),
                parent_folder_id: None,
            })
            .unwrap();
        folders
            .insert(BacnetServerExportFolder {
                folder_id: "ahu".into(),
                display_name: "AHU".into(),
                parent_folder_id: Some("plant".into()),
            })
            .unwrap();
        assert_eq!(
            folders.remove("plant"),
            Err(BacnetServerError::FolderNotEmpty)
        );
        folders.folders.get_mut("plant").unwrap().parent_folder_id = Some("ahu".into());
        assert_eq!(folders.validate(), Err(BacnetServerError::FolderCycle));
    }

    #[test]
    fn export_folder_rejects_missing_parent_and_duplicate_sibling_name() {
        let mut folders = BacnetServerExportFolderTable::default();
        assert_eq!(
            folders.insert(BacnetServerExportFolder {
                folder_id: "orphan".into(),
                display_name: "Orphan".into(),
                parent_folder_id: Some("missing".into()),
            }),
            Err(BacnetServerError::UnknownParentFolder)
        );
        assert!(folders.folders.is_empty(), "failed insert must be atomic");
        folders
            .insert(BacnetServerExportFolder {
                folder_id: "one".into(),
                display_name: "Plant".into(),
                parent_folder_id: None,
            })
            .unwrap();
        assert_eq!(
            folders.insert(BacnetServerExportFolder {
                folder_id: "two".into(),
                display_name: "Plant".into(),
                parent_folder_id: None,
            }),
            Err(BacnetServerError::DuplicateFolderName)
        );
    }

    #[test]
    fn auxiliary_registry_rejects_unknown_schema_versions() {
        let table = BacnetServerAuxObjectTable {
            schema_version: BACNET_SERVER_SCHEMA_VERSION + 1,
            ..BacnetServerAuxObjectTable::default()
        };
        assert_eq!(
            table.validate(),
            Err(BacnetServerError::UnsupportedSchemaVersion)
        );
    }

    #[test]
    fn point_export_descriptors_can_be_organized_in_niagara_export_folders() {
        let mut device = BacnetServerDevice {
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
            notification_classes:
                crate::bacnet_server_events::BacnetNotificationClassTable::default(),
            event_enrollments: crate::bacnet_server_events::BacnetEventEnrollmentTable::default(),
            calendars: crate::bacnet_server_calendar::BacnetCalendarTable::default(),
            schedule_exports: crate::bacnet_server_resources::BacnetScheduleExportTable::default(),
            history_exports: crate::bacnet_server_resources::BacnetHistoryExportTable::default(),
        };
        device
            .export_folders
            .insert(BacnetServerExportFolder {
                folder_id: "ahu".into(),
                display_name: "AHU".into(),
                parent_folder_id: None,
            })
            .unwrap();
        let mut point = analog_output(3);
        point.folder_id = Some("ahu".into());
        device.export_table.insert(point).unwrap();
        device.validate().unwrap();
        assert_eq!(
            device.remove_export_folder("ahu"),
            Err(BacnetServerError::FolderNotEmpty)
        );
        assert_eq!(device.export_folders.folders.len(), 1);
    }

    #[test]
    fn auxiliary_objects_reject_duplicate_names_and_stale_bindings() {
        let mut table = BacnetServerAuxObjectTable::default();
        table.insert(schedule_aux_object(1)).unwrap();
        let mut duplicate = schedule_aux_object(2);
        duplicate.object_name = "AHU-Schedule-1".into();
        assert_eq!(
            table.insert(duplicate),
            Err(BacnetServerError::DuplicateObjectName)
        );
        let mut stale = schedule_aux_object(3);
        stale.component.generation = 0;
        assert_eq!(
            stale.validate(),
            Err(BacnetServerError::InvalidComponentBinding)
        );
    }

    #[test]
    fn priority_array_uses_lowest_number_and_null_relinquishes() {
        let mut object = analog_output(1);
        let p16 = object
            .write_present_value(BacnetServerValue::Real(16.0), BacnetPriority(16))
            .unwrap();
        assert_eq!(p16.present_value, BacnetServerValue::Real(16.0));
        let p8 = object
            .write_present_value(BacnetServerValue::Real(8.0), BacnetPriority(8))
            .unwrap();
        assert_eq!(p8.present_value, BacnetServerValue::Real(8.0));
        let p16_release = object
            .write_present_value(BacnetServerValue::Null, BacnetPriority(16))
            .unwrap();
        assert_eq!(p16_release.present_value, BacnetServerValue::Real(8.0));
        let release_all = object
            .write_present_value(BacnetServerValue::Null, BacnetPriority(8))
            .unwrap();
        assert_eq!(release_all.present_value, BacnetServerValue::Real(18.0));
        assert_eq!(release_all.active_priority, None);
    }

    #[test]
    fn inputs_reject_present_value_writes() {
        let object = BacnetExportObject::new(
            BacnetObjectId {
                object_type: 0,
                instance: 1,
            },
            BacnetExportObjectType::AnalogInput,
            "OutsideAir".into(),
            binding(),
            BacnetServerValue::Real(4.0),
        )
        .unwrap();
        let mut object = object;
        assert_eq!(
            object.write_present_value(BacnetServerValue::Real(5.0), BacnetPriority(8)),
            Err(BacnetServerError::PropertyNotWritable)
        );
    }

    #[test]
    fn rejects_wrong_datatype_nonfinite_and_bad_priority() {
        let mut object = analog_output(1);
        assert_eq!(
            object.write_present_value(BacnetServerValue::Boolean(true), BacnetPriority(8)),
            Err(BacnetServerError::ValueTypeMismatch)
        );
        assert_eq!(
            object.write_present_value(BacnetServerValue::Real(f64::NAN), BacnetPriority(8)),
            Err(BacnetServerError::NonFiniteReal)
        );
        assert_eq!(
            object.write_present_value(BacnetServerValue::Real(1.0), BacnetPriority(0)),
            Err(BacnetServerError::InvalidPriority)
        );
    }

    #[test]
    fn revision_overflow_does_not_partially_commit_priority_slot() {
        let mut object = analog_output(1);
        object.value_revision = u64::MAX;
        let before = object.priority_array.clone();
        assert_eq!(
            object.write_present_value(BacnetServerValue::Real(9.0), BacnetPriority(8)),
            Err(BacnetServerError::RevisionExhausted)
        );
        assert_eq!(object.priority_array, before);
        assert_eq!(object.present_value, BacnetServerValue::Real(18.0));
        assert_eq!(object.value_revision, u64::MAX);
    }

    #[test]
    fn no_revision_change_when_higher_priority_still_controls() {
        let mut object = analog_output(1);
        object
            .write_present_value(BacnetServerValue::Real(10.0), BacnetPriority(4))
            .unwrap();
        let revision = object.value_revision;
        let result = object
            .write_present_value(BacnetServerValue::Real(15.0), BacnetPriority(8))
            .unwrap();
        assert!(!result.changed);
        assert_eq!(result.value_revision, revision);
        assert_eq!(result.present_value, BacnetServerValue::Real(10.0));
    }
}
