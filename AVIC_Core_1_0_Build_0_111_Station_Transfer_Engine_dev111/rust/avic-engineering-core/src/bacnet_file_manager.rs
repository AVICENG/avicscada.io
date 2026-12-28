//! Niagara BACnet File Export Manager projection.
//!
//! The Niagara 4.7 bacnet-wb implementation exposes FileName, FileType,
//! FileSize and LastModified as Learn columns. FileExportOrd is a row binding,
//! not a displayed column; Object_Name is initialized from the allocated
//! Object Identifier and then associated with the selected file name. This
//! module projects the Learn row from a Rust File descriptor plus trusted
//! Station metadata.

use crate::bacnet_server_contract::{
    BacnetObjectId, BacnetServerDevice, BacnetServerFileAccessMethod, BacnetServerFileBinding,
    BacnetServerFileDescriptor, BACNET_MAX_OBJECT_INSTANCE,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const BACNET_FILE_OBJECT_TYPE: u16 = 10;

fn default_file_read_only() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFileExportMetadata {
    /// Stable Station file identity and generation; prevents stale row joins.
    pub binding: BacnetServerFileBinding,
    /// FileExportOrd is the Station file Ord, not a row number.
    pub file_ord: String,
    /// FileName column comes from Station file metadata, not BACnet Object_Name.
    pub file_name: String,
    /// FileType is supplied by the Station file service; never guessed by extension.
    pub file_type: String,
    /// FileSize is the canonical Station resource byte length.
    pub file_size: u64,
    /// Station file access policy used when no BACnet File descriptor exists yet.
    /// Older metadata without an explicit policy defaults to read-only.
    #[serde(default = "default_file_read_only")]
    pub read_only: bool,
    /// LastModified is Unix time in milliseconds from the Station file service.
    pub last_modified_unix_ms: Option<i64>,
}

impl BacnetFileExportMetadata {
    /// Build a File Export Manager row binding from the canonical Station
    /// resource. File type is the declared MIME type, never inferred by suffix.
    pub fn from_station_resource(
        resource: &crate::station_file_resource::StationFileResource,
    ) -> Result<Self, BacnetFileManagerError> {
        resource
            .validate()
            .map_err(|_| BacnetFileManagerError::InvalidMetadata)?;
        let metadata = Self {
            binding: BacnetServerFileBinding {
                station_id: resource.station_id.clone(),
                file_id: resource.file_id.clone(),
                generation: resource.station_generation,
            },
            file_ord: resource.file_ord.clone(),
            file_name: resource.name.clone(),
            file_type: resource.mime_type.clone(),
            file_size: u64::try_from(resource.content.len())
                .map_err(|_| BacnetFileManagerError::InvalidMetadata)?,
            read_only: resource.read_only,
            last_modified_unix_ms: None,
        };
        metadata.validate()?;
        Ok(metadata)
    }

    pub fn validate(&self) -> Result<(), BacnetFileManagerError> {
        if self.binding.station_id.trim().is_empty()
            || self.binding.file_id.trim().is_empty()
            || self.binding.generation == 0
            || self.file_ord.trim().is_empty()
            || self.file_name.trim().is_empty()
            || self.file_type.trim().is_empty()
        {
            return Err(BacnetFileManagerError::InvalidMetadata);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFileExportRow {
    /// BACnet File Object identity; distinct from Station file identity.
    pub object: BacnetObjectId,
    /// Niagara FileExportOrd row binding: the Station file Ord bound to this descriptor.
    /// It is not one of the four custom Learn display columns.
    pub file_export_ord: String,
    pub object_name: String,
    pub file_name: String,
    pub file_type: String,
    pub file_size: u64,
    pub last_modified_unix_ms: Option<i64>,
    pub read_only: bool,
}

/// A Niagara File Export Manager discovery row. Unlike an exported row, a
/// candidate may not yet have a BACnet File object assigned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFileExportCandidate {
    pub binding: BacnetServerFileBinding,
    pub file_ord: String,
    pub file_name: String,
    pub file_type: String,
    pub file_size: u64,
    pub last_modified_unix_ms: Option<i64>,
    pub read_only: bool,
    /// Existing exported identity, if this Station file already has a descriptor.
    pub exported_object: Option<BacnetObjectId>,
    /// Niagara Learn preallocates the next free File Object Identifier for new rows.
    /// Existing exports retain their current identifier.
    pub suggested_object: BacnetObjectId,
    /// Niagara's initial Object_Name editor value is the object identifier text;
    /// the selected Station filename remains a separate Learn cell.
    pub default_object_name: String,
}

/// Hierarchical Niagara File Export Manager Learn result. Directory nodes are
/// expandable groups; leaf rows retain the exact Station Ord binding and the
/// four Learn columns represented by the candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BacnetFileExportLearnNode {
    Directory {
        ord: String,
        name: String,
        children: Vec<BacnetFileExportLearnNode>,
    },
    File {
        candidate: BacnetFileExportCandidate,
    },
}

#[derive(Default)]
struct FileLearnNodeBuilder {
    ord: String,
    name: String,
    children: std::collections::BTreeMap<String, FileLearnNodeBuilder>,
    candidate: Option<BacnetFileExportCandidate>,
}

fn file_ord_segments(
    file_ord: &str,
) -> Result<(String, bool, Vec<String>), BacnetFileManagerError> {
    let (scheme, raw_path) = file_ord
        .split_once(':')
        .ok_or(BacnetFileManagerError::InvalidFileOrd)?;
    if scheme.is_empty()
        || !scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || raw_path.contains('\\')
    {
        return Err(BacnetFileManagerError::InvalidFileOrd);
    }
    let rooted = raw_path.starts_with("^/");
    let path = if rooted {
        &raw_path[2..]
    } else {
        raw_path.trim_start_matches('/')
    };
    let segments = path.split('/').map(str::to_owned).collect::<Vec<_>>();
    if segments.is_empty()
        || segments.iter().any(|segment| {
            segment.is_empty()
                || segment == "."
                || segment == ".."
                || segment.len() > 255
                || segment.chars().any(char::is_control)
        })
    {
        return Err(BacnetFileManagerError::InvalidFileOrd);
    }
    Ok((scheme.to_owned(), rooted, segments))
}

fn compose_file_ord(scheme: &str, rooted: bool, segments: &[String]) -> String {
    if rooted {
        format!("{scheme}:^/{}", segments.join("/"))
    } else {
        format!("{scheme}:{}", segments.join("/"))
    }
}

fn finish_file_learn_node(
    builder: FileLearnNodeBuilder,
) -> Result<BacnetFileExportLearnNode, BacnetFileManagerError> {
    if let Some(candidate) = builder.candidate {
        if !builder.children.is_empty() {
            return Err(BacnetFileManagerError::FileOrdCollision);
        }
        return Ok(BacnetFileExportLearnNode::File { candidate });
    }
    let children = builder
        .children
        .into_values()
        .map(finish_file_learn_node)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BacnetFileExportLearnNode::Directory {
        ord: builder.ord,
        name: builder.name,
        children,
    })
}

/// Recreate Niagara's recursively expandable BIDirectory Learn tree from
/// Station Ord values. A path cannot be both a file and a directory; malformed
/// or traversal-like Ord segments fail closed rather than becoming UI paths.
pub fn build_file_export_learn_tree(
    candidates: &[BacnetFileExportCandidate],
) -> Result<Vec<BacnetFileExportLearnNode>, BacnetFileManagerError> {
    let mut roots = std::collections::BTreeMap::<String, FileLearnNodeBuilder>::new();
    let mut seen_bindings = BTreeSet::new();
    for candidate in candidates {
        if candidate.binding.station_id.trim().is_empty()
            || candidate.binding.file_id.trim().is_empty()
            || candidate.binding.generation == 0
        {
            return Err(BacnetFileManagerError::InvalidMetadata);
        }
        candidate.validate_learn_row()?;
        let binding = (
            candidate.binding.station_id.as_str(),
            candidate.binding.file_id.as_str(),
        );
        if !seen_bindings.insert(binding) {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
        let (scheme, rooted, segments) = file_ord_segments(&candidate.file_ord)?;
        let mut current = &mut roots;
        let mut prefix = Vec::new();
        for (index, segment) in segments.iter().enumerate() {
            prefix.push(segment.clone());
            // Keep distinct Niagara Ord schemes/rooting domains separate
            // even when their visible path segments happen to match.
            let node_key = format!("{scheme}\\0{rooted}\\0{segment}");
            let node = current
                .entry(node_key)
                .or_insert_with(|| FileLearnNodeBuilder {
                    ord: compose_file_ord(&scheme, rooted, &prefix),
                    name: segment.clone(),
                    ..FileLearnNodeBuilder::default()
                });
            if index + 1 == segments.len() {
                if node.candidate.is_some() || !node.children.is_empty() {
                    return Err(BacnetFileManagerError::FileOrdCollision);
                }
                node.candidate = Some(candidate.clone());
            } else {
                if node.candidate.is_some() {
                    return Err(BacnetFileManagerError::FileOrdCollision);
                }
                current = &mut node.children;
            }
        }
    }
    roots.into_values().map(finish_file_learn_node).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetFileManagerError {
    InvalidMetadata,
    MissingMetadata,
    StaleMetadata,
    DuplicateMetadata,
    InvalidDescriptor,
    InstanceSpaceExhausted,
    UnknownExport,
    InvalidFileOrd,
    FileOrdCollision,
}

impl BacnetFileExportCandidate {
    fn validate_learn_row(&self) -> Result<(), BacnetFileManagerError> {
        if self.file_name.trim().is_empty()
            || self.file_name.len() > 255
            || self.file_type.trim().is_empty()
            || self.file_type.len() > 128
            || self.suggested_object.object_type != BACNET_FILE_OBJECT_TYPE
            || self.suggested_object.validate().is_err()
            || self.default_object_name.trim().is_empty()
            || self.default_object_name.len() > 255
        {
            return Err(BacnetFileManagerError::InvalidMetadata);
        }
        Ok(())
    }
}

/// A user-confirmed Niagara File Export Manager Learn selection. The binding
/// identifies a Station resource; the BACnet object identity and editable
/// Object_Name are deliberately separate fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFileExportSelection {
    pub binding: BacnetServerFileBinding,
    pub object: BacnetObjectId,
    pub object_name: String,
    pub archive: bool,
    pub folder_id: Option<String>,
}

/// Convert Unix milliseconds to BACnet Date/Time in UTC without a locale or
/// host-timezone dependency. Values outside BACnet's year-octet range fail
/// rather than silently wrapping.
fn unix_ms_to_bacnet_date_time(
    unix_ms: i64,
) -> Result<
    (
        crate::bacnet_server_calendar::BacnetCalendarDate,
        crate::bacnet_server_calendar::BacnetTime,
    ),
    BacnetFileManagerError,
> {
    let seconds = unix_ms.div_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let z = days
        .checked_add(719_468)
        .ok_or(BacnetFileManagerError::InvalidMetadata)?;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let year_octet = year
        .checked_sub(1900)
        .filter(|value| (0..=254).contains(value))
        .ok_or(BacnetFileManagerError::InvalidMetadata)? as u8;
    let weekday = (days + 3).rem_euclid(7) as u8 + 1; // 1970-01-01 was Thursday.
    let date = crate::bacnet_server_calendar::BacnetCalendarDate {
        year: year_octet,
        month: month as u8,
        day: day as u8,
        weekday,
    };
    let time = crate::bacnet_server_calendar::BacnetTime {
        hour: (day_seconds / 3_600) as u8,
        minute: ((day_seconds % 3_600) / 60) as u8,
        second: (day_seconds % 60) as u8,
        hundredths: ((unix_ms.rem_euclid(1_000) / 10) as u8),
    };
    date.validate()
        .map_err(|_| BacnetFileManagerError::InvalidMetadata)?;
    time.validate()
        .map_err(|_| BacnetFileManagerError::InvalidMetadata)?;
    Ok((date, time))
}

/// Niagara File Export Manager's Learn → Add/Commit projection. The whole
/// selection is validated before descriptors are returned, so a duplicate,
/// stale Station resource, occupied object ID, or invalid row cannot yield a
/// partially-created export set. The caller commits this result through the
/// existing Station Manager transaction.
pub fn prepare_file_export_descriptors(
    device: &BacnetServerDevice,
    candidates: &[BacnetFileExportCandidate],
    selections: &[BacnetFileExportSelection],
) -> Result<Vec<BacnetServerFileDescriptor>, BacnetFileManagerError> {
    let candidate_by_binding: std::collections::BTreeMap<_, _> = candidates
        .iter()
        .map(|candidate| {
            (
                (
                    candidate.binding.station_id.as_str(),
                    candidate.binding.file_id.as_str(),
                ),
                candidate,
            )
        })
        .collect();
    if candidate_by_binding.len() != candidates.len() {
        return Err(BacnetFileManagerError::DuplicateMetadata);
    }

    let mut used_ids: BTreeSet<BacnetObjectId> = device.object_list().into_iter().collect();
    let mut used_names: BTreeSet<String> = device
        .file_descriptors
        .objects
        .values()
        .map(|descriptor| descriptor.object_name.clone())
        .collect();
    let mut used_bindings: BTreeSet<(String, String)> = device
        .file_descriptors
        .objects
        .values()
        .map(|descriptor| {
            (
                descriptor.file.station_id.clone(),
                descriptor.file.file_id.clone(),
            )
        })
        .collect();
    let mut prepared = Vec::with_capacity(selections.len());

    for selection in selections {
        if selection.object.object_type != BACNET_FILE_OBJECT_TYPE
            || selection.object.validate().is_err()
            || selection.object_name.trim().is_empty()
            || selection.object_name.len() > 255
            || selection
                .folder_id
                .as_ref()
                .is_some_and(|id| id.trim().is_empty())
        {
            return Err(BacnetFileManagerError::InvalidDescriptor);
        }
        let key = (
            selection.binding.station_id.as_str(),
            selection.binding.file_id.as_str(),
        );
        let candidate = candidate_by_binding
            .get(&key)
            .ok_or(BacnetFileManagerError::MissingMetadata)?;
        if candidate.binding.generation != selection.binding.generation
            || candidate.exported_object.is_some()
        {
            return Err(BacnetFileManagerError::StaleMetadata);
        }
        if !used_ids.insert(selection.object)
            || !used_names.insert(selection.object_name.clone())
            || !used_bindings.insert((
                selection.binding.station_id.clone(),
                selection.binding.file_id.clone(),
            ))
        {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
        let (modification_date, modification_time) = match candidate.last_modified_unix_ms {
            Some(timestamp) => unix_ms_to_bacnet_date_time(timestamp)?,
            None => (
                crate::bacnet_server_calendar::BacnetCalendarDate {
                    year: 255,
                    month: 255,
                    day: 255,
                    weekday: 255,
                },
                crate::bacnet_server_calendar::BacnetTime {
                    hour: 255,
                    minute: 255,
                    second: 255,
                    hundredths: 255,
                },
            ),
        };
        let descriptor = BacnetServerFileDescriptor {
            id: selection.object,
            object_name: selection.object_name.clone(),
            description: candidate.file_name.clone(),
            file_type: candidate.file_type.clone(),
            archive: selection.archive,
            modification_date,
            modification_time,
            file: selection.binding.clone(),
            access_method: BacnetServerFileAccessMethod::Stream,
            read_only: candidate.read_only,
            file_size: candidate.file_size,
            content_revision: 1,
            folder_id: selection.folder_id.clone(),
        };
        descriptor
            .validate()
            .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
        prepared.push(descriptor);
    }
    Ok(prepared)
}

/// Refresh the live BACnet File object projection from the authoritative Station
/// file inventory. This mirrors Niagara's File Export Manager refresh semantics:
/// Station metadata wins for description, MIME/File_Type, size, access policy
/// and Modification_Date; BACnet object identity, Object_Name, Archive,
/// Access_Method and folder placement remain engineering-owned.
///
/// The update is all-or-nothing. A missing resource, stale Station generation,
/// duplicate Station binding or invalid timestamp rejects the complete refresh.
pub fn reconcile_file_export_metadata(
    device: &BacnetServerDevice,
    metadata: &[BacnetFileExportMetadata],
) -> Result<BacnetServerDevice, BacnetFileManagerError> {
    let mut by_binding = std::collections::BTreeMap::new();
    for item in metadata {
        item.validate()?;
        let key = (
            item.binding.station_id.as_str(),
            item.binding.file_id.as_str(),
        );
        if by_binding.insert(key, item).is_some() {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
    }

    let mut next = device.clone();
    for descriptor in next.file_descriptors.objects.values_mut() {
        descriptor
            .validate()
            .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
        let key = (
            descriptor.file.station_id.as_str(),
            descriptor.file.file_id.as_str(),
        );
        let item = by_binding
            .get(&key)
            .ok_or(BacnetFileManagerError::MissingMetadata)?;
        if item.binding.generation != descriptor.file.generation {
            return Err(BacnetFileManagerError::StaleMetadata);
        }
        let (date, time) = match item.last_modified_unix_ms {
            Some(timestamp) => unix_ms_to_bacnet_date_time(timestamp)?,
            None => (
                crate::bacnet_server_calendar::BacnetCalendarDate {
                    year: 255,
                    month: 255,
                    day: 255,
                    weekday: 255,
                },
                crate::bacnet_server_calendar::BacnetTime {
                    hour: 255,
                    minute: 255,
                    second: 255,
                    hundredths: 255,
                },
            ),
        };
        descriptor.description = item.file_name.clone();
        descriptor.file_type = item.file_type.clone();
        descriptor.file_size = item.file_size;
        descriptor.read_only = item.read_only;
        descriptor.modification_date = date;
        descriptor.modification_time = time;
        descriptor
            .validate()
            .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
    }
    next.file_descriptors
        .validate()
        .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
    Ok(next)
}

/// Editable Niagara File Export Manager columns/properties. Station resource
/// identity and content metadata are intentionally not editable from this form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetFileExportEdit {
    pub object: BacnetObjectId,
    pub expected_content_revision: u64,
    pub object_name: String,
    pub archive: bool,
    pub folder_id: Option<String>,
}

/// Apply a batch of File Export Manager edits as one model transaction.
/// Every row is checked against its observed revision and all resulting
/// Object_Name values are checked globally before the cloned table is returned.
pub fn apply_file_export_edits(
    device: &BacnetServerDevice,
    edits: &[BacnetFileExportEdit],
) -> Result<BacnetServerDevice, BacnetFileManagerError> {
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut by_id = std::collections::BTreeMap::new();
    for edit in edits {
        if edit.object.object_type != BACNET_FILE_OBJECT_TYPE
            || edit.object.validate().is_err()
            || edit.object_name.trim().is_empty()
            || edit.object_name.len() > 255
            || edit.expected_content_revision == 0
            || edit
                .folder_id
                .as_ref()
                .is_some_and(|id| id.trim().is_empty())
        {
            return Err(BacnetFileManagerError::InvalidDescriptor);
        }
        if !ids.insert(edit.object) || !names.insert(edit.object_name.as_str()) {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
        let current = device
            .file_descriptors
            .get(edit.object)
            .map_err(|_| BacnetFileManagerError::UnknownExport)?;
        if current.content_revision != edit.expected_content_revision {
            return Err(BacnetFileManagerError::StaleMetadata);
        }
        by_id.insert(edit.object, edit);
    }

    let mut resulting_names = BTreeSet::new();
    for descriptor in device.file_descriptors.objects.values() {
        let name = by_id
            .get(&descriptor.id)
            .map_or(descriptor.object_name.as_str(), |edit| {
                edit.object_name.as_str()
            });
        if !resulting_names.insert(name) {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
    }

    let mut next = device.clone();
    for edit in edits {
        let descriptor = next
            .file_descriptors
            .objects
            .values_mut()
            .find(|descriptor| descriptor.id == edit.object)
            .ok_or(BacnetFileManagerError::UnknownExport)?;
        descriptor.object_name = edit.object_name.clone();
        descriptor.archive = edit.archive;
        descriptor.folder_id = edit.folder_id.clone();
        descriptor
            .validate()
            .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
    }
    next.file_descriptors
        .validate()
        .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
    Ok(next)
}

/// Niagara File Export Manager Remove: delete the BACnet projection only.
/// The authoritative Station file resource is deliberately retained.
pub fn remove_file_export_descriptors(
    device: &BacnetServerDevice,
    bindings: &[BacnetServerFileBinding],
) -> Result<(BacnetServerDevice, Vec<BacnetServerFileDescriptor>), BacnetFileManagerError> {
    let mut requested = BTreeSet::new();
    let mut targets = Vec::with_capacity(bindings.len());
    for binding in bindings {
        if binding.station_id.trim().is_empty()
            || binding.file_id.trim().is_empty()
            || binding.generation == 0
        {
            return Err(BacnetFileManagerError::InvalidMetadata);
        }
        if !requested.insert((binding.station_id.as_str(), binding.file_id.as_str())) {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
        let descriptor = device
            .file_descriptors
            .objects
            .values()
            .find(|descriptor| {
                descriptor.file.station_id == binding.station_id
                    && descriptor.file.file_id == binding.file_id
            })
            .ok_or(BacnetFileManagerError::UnknownExport)?;
        if descriptor.file.generation != binding.generation {
            return Err(BacnetFileManagerError::StaleMetadata);
        }
        descriptor
            .validate()
            .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
        targets.push(descriptor.id);
    }

    let mut next = device.clone();
    let mut removed = Vec::with_capacity(targets.len());
    for id in targets {
        removed.push(
            next.file_descriptors
                .remove(id)
                .map_err(|_| BacnetFileManagerError::UnknownExport)?,
        );
    }
    next.file_descriptors
        .validate()
        .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
    Ok((next, removed))
}

/// Niagara BBacnetExportTable.getNextInstance(type): first free non-negative
/// instance of the requested object type across the entire exported Object_List.
pub fn next_file_object_instance(
    device: &BacnetServerDevice,
    object_type: u16,
) -> Result<u32, BacnetFileManagerError> {
    let used: BTreeSet<u32> = device
        .object_list()
        .into_iter()
        .filter(|object| object.object_type == object_type)
        .map(|object| object.instance)
        .collect();
    let mut candidate = 0u32;
    for instance in used {
        if instance > candidate {
            return Ok(candidate);
        }
        if instance == candidate {
            candidate = candidate
                .checked_add(1)
                .ok_or(BacnetFileManagerError::InstanceSpaceExhausted)?;
        }
    }
    if candidate <= BACNET_MAX_OBJECT_INSTANCE {
        Ok(candidate)
    } else {
        Err(BacnetFileManagerError::InstanceSpaceExhausted)
    }
}

/// Discover Station files in stable File Ord order and annotate existing BACnet
/// File descriptors. This is the File Export Manager's Learn source: unexported
/// resources remain visible and can be assigned without duplicating Station data.
pub fn discover_file_export_candidates(
    device: &BacnetServerDevice,
    metadata: &[BacnetFileExportMetadata],
) -> Result<Vec<BacnetFileExportCandidate>, BacnetFileManagerError> {
    let mut by_binding = std::collections::BTreeMap::new();
    for item in metadata {
        item.validate()?;
        let key = (
            item.binding.station_id.as_str(),
            item.binding.file_id.as_str(),
        );
        if by_binding.insert(key, item).is_some() {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
    }

    let mut descriptor_by_binding = std::collections::BTreeMap::new();
    for descriptor in device.file_descriptors.objects.values() {
        descriptor
            .validate()
            .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
        let key = (
            descriptor.file.station_id.as_str(),
            descriptor.file.file_id.as_str(),
        );
        if descriptor_by_binding.insert(key, descriptor).is_some() {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
        let item = by_binding
            .get(&key)
            .ok_or(BacnetFileManagerError::MissingMetadata)?;
        if item.binding.generation != descriptor.file.generation {
            return Err(BacnetFileManagerError::StaleMetadata);
        }
    }

    // Niagara Learn presents rows in Station file Ord order and allocates
    // object instances against the complete File object namespace, including
    // exports not present in the current Station file listing.
    let mut ordered: Vec<_> = metadata.iter().collect();
    ordered.sort_by(|left, right| left.file_ord.cmp(&right.file_ord));
    let mut used_instances: BTreeSet<u32> = device
        .file_descriptors
        .objects
        .values()
        .filter(|descriptor| descriptor.id.object_type == BACNET_FILE_OBJECT_TYPE)
        .map(|descriptor| descriptor.id.instance)
        .collect();

    let mut candidates = Vec::with_capacity(ordered.len());
    for item in ordered {
        let key = (
            item.binding.station_id.as_str(),
            item.binding.file_id.as_str(),
        );
        let descriptor = descriptor_by_binding.get(&key);
        let object = match descriptor {
            Some(existing) => existing.id,
            None => {
                let mut instance = 0u32;
                while used_instances.contains(&instance) {
                    instance = instance
                        .checked_add(1)
                        .filter(|value| *value <= BACNET_MAX_OBJECT_INSTANCE)
                        .ok_or(BacnetFileManagerError::InstanceSpaceExhausted)?;
                }
                used_instances.insert(instance);
                BacnetObjectId {
                    object_type: BACNET_FILE_OBJECT_TYPE,
                    instance,
                }
            }
        };
        candidates.push(BacnetFileExportCandidate {
            binding: item.binding.clone(),
            file_ord: item.file_ord.clone(),
            file_name: item.file_name.clone(),
            file_type: item.file_type.clone(),
            file_size: item.file_size,
            last_modified_unix_ms: item.last_modified_unix_ms,
            read_only: descriptor.map_or(item.read_only, |value| value.read_only),
            exported_object: descriptor.map(|value| value.id),
            suggested_object: object,
            default_object_name: format!("file,{}", object.instance),
        });
    }
    Ok(candidates)
}

/// Build File Export Manager rows from descriptors and Station metadata.
/// FileExportOrd is the Station file Ord; it is not a numeric display index.
pub fn file_export_rows(
    device: &BacnetServerDevice,
    metadata: &[BacnetFileExportMetadata],
) -> Result<Vec<BacnetFileExportRow>, BacnetFileManagerError> {
    let mut by_binding = std::collections::BTreeMap::new();
    for item in metadata {
        item.validate()?;
        let key = (
            item.binding.station_id.as_str(),
            item.binding.file_id.as_str(),
        );
        if by_binding.insert(key, item).is_some() {
            return Err(BacnetFileManagerError::DuplicateMetadata);
        }
    }

    let mut descriptors: Vec<_> = device.file_descriptors.objects.values().collect();
    descriptors.sort_by_key(|file| (file.id.object_type, file.id.instance));

    let mut rows = Vec::with_capacity(descriptors.len());
    for file in descriptors {
        file.validate()
            .map_err(|_| BacnetFileManagerError::InvalidDescriptor)?;
        let key = (file.file.station_id.as_str(), file.file.file_id.as_str());
        let item = by_binding
            .get(&key)
            .ok_or(BacnetFileManagerError::MissingMetadata)?;
        if item.binding.generation != file.file.generation {
            return Err(BacnetFileManagerError::StaleMetadata);
        }
        rows.push(BacnetFileExportRow {
            object: file.id,
            file_export_ord: item.file_ord.clone(),
            object_name: file.object_name.clone(),
            file_name: item.file_name.clone(),
            file_type: item.file_type.clone(),
            file_size: file.file_size,
            last_modified_unix_ms: item.last_modified_unix_ms,
            read_only: file.read_only,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_contract::{
        BacnetServerDevice, BacnetServerFileAccessMethod, BacnetServerFileBinding,
        BacnetServerFileDescriptor,
    };

    fn device() -> BacnetServerDevice {
        let mut device = BacnetServerDevice {
            device_instance: 1,
            object_name: "AVIC".into(),
            vendor_identifier: 999,
            vendor_name: "AVIC".into(),
            model_name: "AVIC".into(),
            firmware_revision: "1".into(),
            application_software_version: "1".into(),
            protocol_revision: 19,
            max_apdu_length_accepted: 1476,
            segmentation_supported: crate::bacnet_server_contract::BacnetSegmentationSupport::Both,
            export_table: Default::default(),
            auxiliary_objects: Default::default(),
            export_folders: Default::default(),
            file_descriptors: Default::default(),
            notification_classes: Default::default(),
            event_enrollments: Default::default(),
            calendars: Default::default(),
            schedule_exports: Default::default(),
            history_exports: Default::default(),
        };
        for (instance, name, size) in [(12, "backup-b", 200), (2, "backup-a", 100)] {
            device
                .file_descriptors
                .insert(BacnetServerFileDescriptor {
                    id: BacnetObjectId {
                        object_type: 10,
                        instance,
                    },
                    object_name: format!("Export_{instance}"),
                    description: String::new(),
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
                        file_id: name.into(),
                        generation: 7,
                    },
                    access_method: BacnetServerFileAccessMethod::Stream,
                    read_only: true,
                    file_size: size,
                    content_revision: 1,
                    folder_id: None,
                })
                .unwrap();
        }
        device
    }

    fn metadata(file_id: &str, name: &str) -> BacnetFileExportMetadata {
        BacnetFileExportMetadata {
            binding: BacnetServerFileBinding {
                station_id: "station-1".into(),
                file_id: file_id.into(),
                generation: 7,
            },
            file_ord: format!("file:^/{file_id}"),
            file_name: name.into(),
            file_type: "application/octet-stream".into(),
            file_size: if file_id == "backup-a" { 100 } else { 200 },
            read_only: false,
            last_modified_unix_ms: Some(1_800_000_000_000),
        }
    }

    #[test]
    fn projects_station_file_resource_to_niagara_file_export_metadata() {
        let resource = crate::station_file_resource::StationFileResource {
            schema_version: crate::station_file_resource::STATION_FILE_RESOURCE_SCHEMA_VERSION,
            station_id: "station-1".into(),
            station_generation: 7,
            file_id: "backup-a".into(),
            file_ord: "station:files/backup-a".into(),
            name: "backup-2025.bin".into(),
            mime_type: "application/octet-stream".into(),
            revision: 3,
            read_only: true,
            content: b"backup".to_vec(),
        };
        let metadata = BacnetFileExportMetadata::from_station_resource(&resource).unwrap();
        assert_eq!(metadata.binding.file_id, "backup-a");
        assert_eq!(metadata.binding.generation, 7);
        assert_eq!(metadata.file_ord, "station:files/backup-a");
        assert_eq!(metadata.file_name, "backup-2025.bin");
        assert_eq!(metadata.file_type, "application/octet-stream");
        assert_eq!(metadata.file_size, 6);
        assert!(metadata.read_only);
        assert_eq!(metadata.last_modified_unix_ms, None);
    }

    #[test]
    fn legacy_file_export_metadata_defaults_to_read_only() {
        let value = serde_json::json!({
            "binding": {
                "station_id": "station-1",
                "file_id": "legacy-file",
                "generation": 7
            },
            "file_ord": "file:^/legacy-file",
            "file_name": "legacy.bin",
            "file_type": "application/octet-stream",
            "file_size": 1,
            "last_modified_unix_ms": null
        });
        let metadata: BacnetFileExportMetadata = serde_json::from_value(value).unwrap();
        assert!(metadata.read_only);
    }

    #[test]
    fn discovers_unexported_station_files_and_marks_existing_exports() {
        let device = device();
        let candidates = discover_file_export_candidates(
            &device,
            &[
                metadata("backup-b", "backup-2026.bin"),
                metadata("new-file", "new-file.txt"),
                metadata("backup-a", "backup-2025.bin"),
            ],
        )
        .unwrap();
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].file_ord, "file:^/backup-a");
        assert_eq!(candidates[0].exported_object.unwrap().instance, 2);
        assert_eq!(candidates[1].file_ord, "file:^/backup-b");
        assert_eq!(candidates[1].exported_object.unwrap().instance, 12);
        assert_eq!(candidates[2].file_ord, "file:^/new-file");
        assert_eq!(candidates[2].exported_object, None);
        assert_eq!(
            candidates[2].suggested_object.object_type,
            BACNET_FILE_OBJECT_TYPE
        );
        assert_eq!(candidates[2].suggested_object.instance, 0);
        assert_eq!(candidates[2].default_object_name, "file,0");
    }

    fn learn_candidate(
        file_id: &str,
        file_ord: &str,
        file_name: &str,
    ) -> BacnetFileExportCandidate {
        BacnetFileExportCandidate {
            binding: BacnetServerFileBinding {
                station_id: "station-1".into(),
                file_id: file_id.into(),
                generation: 7,
            },
            file_ord: file_ord.into(),
            file_name: file_name.into(),
            file_type: "application/octet-stream".into(),
            file_size: 12,
            last_modified_unix_ms: None,
            read_only: true,
            exported_object: None,
            suggested_object: BacnetObjectId {
                object_type: 10,
                instance: 0,
            },
            default_object_name: "file,0".into(),
        }
    }

    #[test]
    fn file_export_learn_tree_groups_nested_station_directories() {
        let tree = build_file_export_learn_tree(&[
            learn_candidate(
                "a",
                "station:files/backups/controller-a.bin",
                "controller-a.bin",
            ),
            learn_candidate(
                "b",
                "station:files/backups/nested/controller-b.bin",
                "controller-b.bin",
            ),
            learn_candidate("c", "station:files/logs/today.log", "today.log"),
        ])
        .unwrap();
        assert_eq!(tree.len(), 1);
        match &tree[0] {
            BacnetFileExportLearnNode::Directory { name, children, .. } => {
                assert_eq!(name, "files");
                assert_eq!(children.len(), 2);
                match &children[0] {
                    BacnetFileExportLearnNode::Directory { name, children, .. } => {
                        assert_eq!(name, "backups");
                        assert_eq!(children.len(), 2);
                        assert!(matches!(
                            &children[0],
                            BacnetFileExportLearnNode::File { .. }
                        ));
                        assert!(matches!(
                            &children[1],
                            BacnetFileExportLearnNode::Directory { .. }
                        ));
                    }
                    other => panic!("expected backups directory, got {other:?}"),
                }
            }
            other => panic!("expected Station root directory, got {other:?}"),
        }
    }

    #[test]
    fn file_export_learn_tree_rejects_traversal_and_file_directory_collisions() {
        assert_eq!(
            build_file_export_learn_tree(&[learn_candidate(
                "bad",
                "station:files/../secret",
                "secret"
            )]),
            Err(BacnetFileManagerError::InvalidFileOrd)
        );
        assert_eq!(
            build_file_export_learn_tree(&[
                learn_candidate("file", "station:files/backups", "backups"),
                learn_candidate("child", "station:files/backups/child.bin", "child.bin"),
            ]),
            Err(BacnetFileManagerError::FileOrdCollision)
        );
    }

    #[test]
    fn projects_niagara_learn_columns_and_keeps_station_file_identity_separate() {
        let rows = file_export_rows(
            &device(),
            &[
                metadata("backup-b", "backup-2026.bin"),
                metadata("backup-a", "backup-2025.bin"),
            ],
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].object.instance, 2);
        assert_eq!(rows[0].file_export_ord, "file:^/backup-a");
        assert_eq!(rows[0].object_name, "Export_2");
        assert_eq!(rows[0].file_name, "backup-2025.bin");
        assert_eq!(rows[0].file_type, "application/octet-stream");
        assert_eq!(rows[0].file_size, 100);
        assert_eq!(rows[0].last_modified_unix_ms, Some(1_800_000_000_000));
        assert!(rows[0].read_only);
        assert_eq!(rows[1].object.instance, 12);
    }

    #[test]
    fn rejects_missing_or_stale_station_metadata() {
        let device = device();
        assert_eq!(
            file_export_rows(&device, &[metadata("backup-a", "backup-2025.bin")]),
            Err(BacnetFileManagerError::MissingMetadata)
        );
        let mut stale = metadata("backup-a", "backup-2025.bin");
        stale.binding.generation = 6;
        assert_eq!(
            file_export_rows(&device, &[stale, metadata("backup-b", "backup-2026.bin")]),
            Err(BacnetFileManagerError::StaleMetadata)
        );
    }

    #[test]
    fn rejects_duplicate_station_metadata() {
        let device = device();
        assert_eq!(
            file_export_rows(
                &device,
                &[
                    metadata("backup-a", "backup-2025.bin"),
                    metadata("backup-a", "duplicate.bin"),
                    metadata("backup-b", "backup-2026.bin"),
                ],
            ),
            Err(BacnetFileManagerError::DuplicateMetadata)
        );
    }

    #[test]
    fn prepares_selected_learn_rows_as_atomic_file_descriptors() {
        let device = device();
        let candidates =
            discover_file_export_candidates(&device, &[metadata("new-file", "new-file.bin")])
                .unwrap();
        let candidate = &candidates[0];
        let selection = BacnetFileExportSelection {
            binding: candidate.binding.clone(),
            object: candidate.suggested_object,
            object_name: candidate.default_object_name.clone(),
            archive: false,
            folder_id: None,
        };
        let descriptors =
            prepare_file_export_descriptors(&device, &candidates, &[selection.clone()]).unwrap();
        assert_eq!(descriptors.len(), 1);
        assert_eq!(descriptors[0].id, candidate.suggested_object);
        assert_eq!(descriptors[0].object_name, "file,0");
        assert_eq!(descriptors[0].file.file_id, "new-file");
        assert_eq!(descriptors[0].file_size, candidate.file_size);
        assert_eq!(descriptors[0].modification_date.year, 127);

        assert_eq!(
            prepare_file_export_descriptors(&device, &candidates, &[selection.clone(), selection]),
            Err(BacnetFileManagerError::DuplicateMetadata)
        );
    }

    #[test]
    fn rejects_stale_or_already_exported_file_learn_selection() {
        let device = device();
        let candidates = discover_file_export_candidates(
            &device,
            &[
                metadata("backup-a", "backup-2025.bin"),
                metadata("backup-b", "backup-2026.bin"),
            ],
        )
        .unwrap();
        let selection = BacnetFileExportSelection {
            binding: candidates[0].binding.clone(),
            object: candidates[0].suggested_object,
            object_name: "re-export".into(),
            archive: false,
            folder_id: None,
        };
        assert_eq!(
            prepare_file_export_descriptors(&device, &candidates, &[selection]),
            Err(BacnetFileManagerError::StaleMetadata)
        );
    }

    #[test]
    fn reconciles_station_file_metadata_without_changing_bacnet_identity() {
        let original = device();
        let refreshed = reconcile_file_export_metadata(
            &original,
            &[
                metadata("backup-a", "renamed-backup.bin"),
                metadata("backup-b", "backup-current.bin"),
            ],
        )
        .unwrap();
        let before = original
            .file_descriptors
            .get(BacnetObjectId {
                object_type: BACNET_FILE_OBJECT_TYPE,
                instance: 2,
            })
            .unwrap();
        let after = refreshed
            .file_descriptors
            .get(BacnetObjectId {
                object_type: BACNET_FILE_OBJECT_TYPE,
                instance: 2,
            })
            .unwrap();
        assert_eq!(after.id, before.id);
        assert_eq!(after.object_name, before.object_name);
        assert_eq!(after.archive, before.archive);
        assert_eq!(after.access_method, before.access_method);
        assert_eq!(after.file.file_id, before.file.file_id);
        assert_eq!(after.description, "renamed-backup.bin");
        assert_eq!(after.file_size, 100);
        assert!(!after.read_only);
        assert_eq!(after.modification_date.year, 127);
    }

    #[test]
    fn file_metadata_reconciliation_rejects_stale_generation_atomically() {
        let original = device();
        let mut stale = metadata("backup-a", "renamed.bin");
        stale.binding.generation = 6;
        assert_eq!(
            reconcile_file_export_metadata(
                &original,
                &[stale, metadata("backup-b", "backup-current.bin")],
            ),
            Err(BacnetFileManagerError::StaleMetadata)
        );
        assert_eq!(
            original
                .file_descriptors
                .get(BacnetObjectId {
                    object_type: BACNET_FILE_OBJECT_TYPE,
                    instance: 2,
                })
                .unwrap()
                .description,
            ""
        );
    }

    #[test]
    fn applies_file_export_edits_as_one_revision_fenced_transaction() {
        let original = device();
        let edits = [
            BacnetFileExportEdit {
                object: BacnetObjectId {
                    object_type: 10,
                    instance: 2,
                },
                expected_content_revision: 1,
                object_name: "Backup_A".into(),
                archive: true,
                folder_id: Some("backups".into()),
            },
            BacnetFileExportEdit {
                object: BacnetObjectId {
                    object_type: 10,
                    instance: 12,
                },
                expected_content_revision: 1,
                object_name: "Backup_B".into(),
                archive: false,
                folder_id: None,
            },
        ];
        let updated = apply_file_export_edits(&original, &edits).unwrap();
        let first = updated.file_descriptors.get(edits[0].object).unwrap();
        assert_eq!(first.object_name, "Backup_A");
        assert!(first.archive);
        assert_eq!(first.folder_id.as_deref(), Some("backups"));
        assert_eq!(first.content_revision, 1);
        assert_eq!(
            original
                .file_descriptors
                .get(edits[0].object)
                .unwrap()
                .object_name,
            "Export_2"
        );
    }

    #[test]
    fn file_export_edits_reject_revision_conflict_and_name_collision_atomically() {
        let original = device();
        let stale = BacnetFileExportEdit {
            object: BacnetObjectId {
                object_type: 10,
                instance: 2,
            },
            expected_content_revision: 9,
            object_name: "Renamed".into(),
            archive: true,
            folder_id: None,
        };
        assert_eq!(
            apply_file_export_edits(&original, &[stale]),
            Err(BacnetFileManagerError::StaleMetadata)
        );
        let collision = [
            BacnetFileExportEdit {
                object: BacnetObjectId {
                    object_type: 10,
                    instance: 2,
                },
                expected_content_revision: 1,
                object_name: "Shared".into(),
                archive: true,
                folder_id: None,
            },
            BacnetFileExportEdit {
                object: BacnetObjectId {
                    object_type: 10,
                    instance: 12,
                },
                expected_content_revision: 1,
                object_name: "Shared".into(),
                archive: false,
                folder_id: None,
            },
        ];
        assert_eq!(
            apply_file_export_edits(&original, &collision),
            Err(BacnetFileManagerError::DuplicateMetadata)
        );
        assert_eq!(original.file_descriptors.objects.len(), 2);
    }

    #[test]
    fn removes_selected_file_exports_without_deleting_station_files() {
        let original = device();
        let binding = BacnetServerFileBinding {
            station_id: "station-1".into(),
            file_id: "backup-a".into(),
            generation: 7,
        };
        let (updated, removed) = remove_file_export_descriptors(&original, &[binding]).unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id.instance, 2);
        assert!(updated
            .file_descriptors
            .get(BacnetObjectId {
                object_type: BACNET_FILE_OBJECT_TYPE,
                instance: 2,
            })
            .is_err());
        assert!(original
            .file_descriptors
            .get(BacnetObjectId {
                object_type: BACNET_FILE_OBJECT_TYPE,
                instance: 2,
            })
            .is_ok());
    }

    #[test]
    fn file_export_remove_is_atomic_for_unknown_or_stale_bindings() {
        let original = device();
        let stale = BacnetServerFileBinding {
            station_id: "station-1".into(),
            file_id: "backup-a".into(),
            generation: 6,
        };
        let missing = BacnetServerFileBinding {
            station_id: "station-1".into(),
            file_id: "missing".into(),
            generation: 7,
        };
        assert_eq!(
            remove_file_export_descriptors(&original, &[stale]),
            Err(BacnetFileManagerError::StaleMetadata)
        );
        assert_eq!(
            remove_file_export_descriptors(&original, &[missing]),
            Err(BacnetFileManagerError::UnknownExport)
        );
        assert_eq!(original.file_descriptors.objects.len(), 2);
    }

    #[test]
    fn allocates_first_free_instance_across_file_exports() {
        let mut device = device();
        assert_eq!(next_file_object_instance(&device, 10), Ok(0));
        device
            .file_descriptors
            .insert(BacnetServerFileDescriptor {
                id: BacnetObjectId {
                    object_type: 10,
                    instance: 0,
                },
                object_name: "Export_0".into(),
                description: String::new(),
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
                    file_id: "backup-zero".into(),
                    generation: 7,
                },
                access_method: BacnetServerFileAccessMethod::Stream,
                read_only: true,
                file_size: 0,
                content_revision: 1,
                folder_id: None,
            })
            .unwrap();
        assert_eq!(next_file_object_instance(&device, 10), Ok(1));
    }
}
