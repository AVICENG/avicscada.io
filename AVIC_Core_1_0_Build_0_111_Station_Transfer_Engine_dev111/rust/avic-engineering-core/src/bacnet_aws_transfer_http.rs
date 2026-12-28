//! Niagara bacnetAws BacnetAwsServlet and Backup/Restore job HTTP contract port.
//!
//! The Niagara servlet exposed POST /backup, POST /restore and
//! GET /download/{job}/{file}. Rust keeps that surface but replaces Niagara
//! ordinals, synchronous servlet-thread waiting and plaintext password fields
//! with Station-resolved device targets, asynchronous transfer IDs and
//! SecretStore references. The HTTP adapter streams only a Station-committed
//! transfer; it never owns a filesystem path or a BACnet socket.

use crate::bacnet_aws::{
    BacnetAwsAuthorization, BacnetAwsBackupPlan, BacnetAwsError, BacnetAwsRestorePlan,
    BacnetAwsTransferPhase, BacnetAwsTransferState,
};
use serde::{Deserialize, Serialize};

pub const BACNET_AWS_BACKUP_ROUTE: &str = "/backup";
pub const BACNET_AWS_RESTORE_ROUTE: &str = "/restore";
pub const BACNET_AWS_DOWNLOAD_PREFIX: &str = "/download/";
pub const BACNET_AWS_MAX_RESTORE_BYTES: u64 = 1_073_741_824;
pub const BACNET_AWS_RESTORE_PART_NAME: &str = "file";
pub const BACNET_AWS_TRANSFER_CONTENT_TYPE: &str = "application/octet-stream";
pub const BACNET_AWS_NO_CACHE: &str = "no-store, no-cache, must-revalidate";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetAwsHttpMethod {
    Get,
    Post,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "route", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAwsTransferHttpRoute {
    Backup,
    Restore,
    Download {
        transfer_id: String,
        file_name: String,
    },
}

impl BacnetAwsTransferHttpRoute {
    /// Match Niagara servlet route shapes without accepting extra path
    /// segments, encoded separators, query fragments or ambiguous filenames.
    pub fn parse(
        method: BacnetAwsHttpMethod,
        path: &str,
    ) -> Result<Self, BacnetAwsTransferHttpError> {
        if path.is_empty() || path.chars().any(|ch| matches!(ch, '?' | '#' | '\\' | '%')) {
            return Err(BacnetAwsTransferHttpError::InvalidRoute);
        }
        match (method, path) {
            (BacnetAwsHttpMethod::Post, BACNET_AWS_BACKUP_ROUTE) => Ok(Self::Backup),
            (BacnetAwsHttpMethod::Post, BACNET_AWS_RESTORE_ROUTE) => Ok(Self::Restore),
            (BacnetAwsHttpMethod::Get, value) if value.starts_with(BACNET_AWS_DOWNLOAD_PREFIX) => {
                let mut parts = value[BACNET_AWS_DOWNLOAD_PREFIX.len()..].split('/');
                let transfer_id = parts
                    .next()
                    .ok_or(BacnetAwsTransferHttpError::InvalidRoute)?;
                let file_name = parts
                    .next()
                    .ok_or(BacnetAwsTransferHttpError::InvalidRoute)?;
                if parts.next().is_some()
                    || !valid_transfer_id(transfer_id)
                    || !valid_file_name(file_name)
                {
                    return Err(BacnetAwsTransferHttpError::InvalidRoute);
                }
                Ok(Self::Download {
                    transfer_id: transfer_id.to_owned(),
                    file_name: file_name.to_owned(),
                })
            }
            _ => Err(BacnetAwsTransferHttpError::NotFound),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsTransferHttpContext {
    pub principal_id: String,
    pub audit_correlation_id: String,
    pub active_generation: u64,
    pub https: bool,
}

impl BacnetAwsTransferHttpContext {
    fn validate_authorization(
        &self,
        authorization: &BacnetAwsAuthorization,
        required_permission: &str,
        secret_ref: Option<&str>,
    ) -> Result<(), BacnetAwsTransferHttpError> {
        if self.principal_id.is_empty()
            || self.principal_id.len() > 256
            || self.audit_correlation_id.is_empty()
            || self.audit_correlation_id.len() > 128
            || self.active_generation == 0
        {
            return Err(BacnetAwsTransferHttpError::InvalidContext);
        }
        if !authorization.authorized
            || authorization.permission != required_permission
            || authorization.principal_id != self.principal_id
            || authorization.audit_correlation_id != self.audit_correlation_id
            || authorization.generation != self.active_generation
        {
            return Err(BacnetAwsTransferHttpError::Unauthorized);
        }
        if secret_ref.is_some() && !self.https {
            return Err(BacnetAwsTransferHttpError::HttpsRequired);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsRestoreUpload {
    /// Original multipart filename; used only as metadata, never as a path.
    pub file_name: String,
    pub part_name: String,
    pub content_type: String,
    pub byte_length: u64,
    pub sha256: String,
}

impl BacnetAwsRestoreUpload {
    pub fn validate(&self) -> Result<(), BacnetAwsTransferHttpError> {
        if self.part_name != BACNET_AWS_RESTORE_PART_NAME
            || self.content_type != BACNET_AWS_TRANSFER_CONTENT_TYPE
            || !valid_file_name(&self.file_name)
            || self.byte_length == 0
            || self.byte_length > BACNET_AWS_MAX_RESTORE_BYTES
            || !valid_sha256(&self.sha256)
        {
            return Err(BacnetAwsTransferHttpError::InvalidUpload);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAwsTransferHttpOperation {
    SubmitBackup {
        transfer_id: String,
        plan: BacnetAwsBackupPlan,
        download_file_name: String,
        device_directory_name: String,
    },
    SubmitRestore {
        transfer_id: String,
        plan: BacnetAwsRestorePlan,
        upload: BacnetAwsRestoreUpload,
    },
    DownloadCommitted {
        transfer_id: String,
        file_name: String,
        generation: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "body", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetAwsTransferHttpBody {
    Accepted {
        transfer_id: String,
        device_directory_name: Option<String>,
    },
    DownloadStream {
        transfer_id: String,
        file_name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetAwsTransferHttpResponse {
    pub status: u16,
    pub content_type: String,
    pub cache_control: String,
    pub content_disposition: Option<String>,
    pub body: BacnetAwsTransferHttpBody,
}

impl BacnetAwsTransferHttpResponse {
    pub fn accepted(
        transfer_id: &str,
        device_directory_name: Option<&str>,
    ) -> Result<Self, BacnetAwsTransferHttpError> {
        if !valid_transfer_id(transfer_id)
            || device_directory_name.is_some_and(|name| !valid_file_name(name))
        {
            return Err(BacnetAwsTransferHttpError::InvalidTransferId);
        }
        Ok(Self {
            status: 202,
            content_type: "text/plain; charset=utf-8".to_owned(),
            cache_control: BACNET_AWS_NO_CACHE.to_owned(),
            content_disposition: None,
            body: BacnetAwsTransferHttpBody::Accepted {
                transfer_id: transfer_id.to_owned(),
                device_directory_name: device_directory_name.map(str::to_owned),
            },
        })
    }

    pub fn download(
        transfer_id: &str,
        file_name: &str,
    ) -> Result<Self, BacnetAwsTransferHttpError> {
        if !valid_transfer_id(transfer_id) || !valid_file_name(file_name) {
            return Err(BacnetAwsTransferHttpError::InvalidDownloadName);
        }
        Ok(Self {
            status: 200,
            content_type: BACNET_AWS_TRANSFER_CONTENT_TYPE.to_owned(),
            cache_control: BACNET_AWS_NO_CACHE.to_owned(),
            content_disposition: Some(format!("attachment; filename=\"{file_name}\"")),
            body: BacnetAwsTransferHttpBody::DownloadStream {
                transfer_id: transfer_id.to_owned(),
                file_name: file_name.to_owned(),
            },
        })
    }
}

/// Validate a Niagara backup request after the API adapter has resolved the
/// supplied network identity against the signed Station model. A raw Niagara
/// BOrd/networkOrd is intentionally not accepted as a device target.
pub fn prepare_backup(
    context: &BacnetAwsTransferHttpContext,
    transfer_id: &str,
    download_file_name: &str,
    device_directory_name: &str,
    plan: BacnetAwsBackupPlan,
) -> Result<BacnetAwsTransferHttpOperation, BacnetAwsTransferHttpError> {
    validate_transfer_id(transfer_id)?;
    if !valid_file_name(download_file_name) || !valid_file_name(device_directory_name) {
        return Err(BacnetAwsTransferHttpError::InvalidDownloadName);
    }
    context.validate_authorization(
        &plan.authorization,
        "bacnet.device.backup",
        plan.secret_ref.as_deref(),
    )?;
    if plan.generation != context.active_generation {
        return Err(BacnetAwsTransferHttpError::StaleGeneration);
    }
    plan.validate()
        .map_err(BacnetAwsTransferHttpError::PlanRejected)?;
    Ok(BacnetAwsTransferHttpOperation::SubmitBackup {
        transfer_id: transfer_id.to_owned(),
        plan,
        download_file_name: download_file_name.to_owned(),
        device_directory_name: device_directory_name.to_owned(),
    })
}

/// Validate multipart restore metadata. The caller streams bytes into the
/// Station transfer store in bounded chunks; the API does not buffer a body.
pub fn prepare_restore(
    context: &BacnetAwsTransferHttpContext,
    transfer_id: &str,
    plan: BacnetAwsRestorePlan,
    upload: BacnetAwsRestoreUpload,
) -> Result<BacnetAwsTransferHttpOperation, BacnetAwsTransferHttpError> {
    validate_transfer_id(transfer_id)?;
    context.validate_authorization(
        &plan.authorization,
        "bacnet.device.restore",
        plan.secret_ref.as_deref(),
    )?;
    if plan.generation != context.active_generation {
        return Err(BacnetAwsTransferHttpError::StaleGeneration);
    }
    plan.validate()
        .map_err(BacnetAwsTransferHttpError::PlanRejected)?;
    upload.validate()?;
    Ok(BacnetAwsTransferHttpOperation::SubmitRestore {
        transfer_id: transfer_id.to_owned(),
        plan,
        upload,
    })
}

/// Niagara waited synchronously for a live BackupJob in a request thread.
/// AVIC exposes a download only after Station has durably committed the
/// transfer and the generation still matches the active Station.
pub fn prepare_download(
    context: &BacnetAwsTransferHttpContext,
    authorization: &BacnetAwsAuthorization,
    transfer: &BacnetAwsTransferState,
    file_name: &str,
) -> Result<BacnetAwsTransferHttpOperation, BacnetAwsTransferHttpError> {
    context.validate_authorization(authorization, "bacnet.device.backup", None)?;
    transfer
        .validate()
        .map_err(BacnetAwsTransferHttpError::PlanRejected)?;
    if transfer.expected_generation != context.active_generation {
        return Err(BacnetAwsTransferHttpError::StaleGeneration);
    }
    if transfer.phase != BacnetAwsTransferPhase::Completed {
        return Err(BacnetAwsTransferHttpError::TransferNotCommitted);
    }
    if !valid_file_name(file_name) {
        return Err(BacnetAwsTransferHttpError::InvalidDownloadName);
    }
    Ok(BacnetAwsTransferHttpOperation::DownloadCommitted {
        transfer_id: transfer.transfer_id.clone(),
        file_name: file_name.to_owned(),
        generation: context.active_generation,
    })
}

pub fn validate_transfer_id(value: &str) -> Result<(), BacnetAwsTransferHttpError> {
    if valid_transfer_id(value) {
        Ok(())
    } else {
        Err(BacnetAwsTransferHttpError::InvalidTransferId)
    }
}

fn valid_transfer_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
}

fn valid_file_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && !value.starts_with('.')
        && !value.ends_with('.')
        && !value.ends_with(' ')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_. ".contains(&byte))
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetAwsTransferHttpError {
    InvalidRoute,
    NotFound,
    InvalidContext,
    Unauthorized,
    HttpsRequired,
    InvalidTransferId,
    InvalidDownloadName,
    InvalidUpload,
    StaleGeneration,
    TransferNotCommitted,
    PlanRejected(BacnetAwsError),
}
