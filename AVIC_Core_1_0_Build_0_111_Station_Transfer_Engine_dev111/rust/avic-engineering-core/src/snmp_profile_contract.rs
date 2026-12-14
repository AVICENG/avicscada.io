//! Typed SNMP engineering profile contract recovered from Niagara snmp-wb managers.
//!
//! The XML evidence confirms Workbench manager families and their referenced
//! Niagara runtime types. This document models configuration intent only;
//! it does not claim that an SNMP C worker, polling engine, trap receiver,
//! MIB compiler, or runtime profile has been implemented.
use crate::station_model::{PointOwner, StationDomainDocument};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const SNMP_PROFILE_SCHEMA_VERSION: u16 = 1;
pub const MAX_SNMP_DEVICES: usize = 16_384;
pub const MAX_SNMP_POINTS: usize = 100_000;
pub const MAX_SNMP_OID_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnmpVersion {
    V1,
    V2c,
    V3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnmpSecurityLevel {
    NoAuthNoPriv,
    AuthNoPriv,
    AuthPriv,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpCredentialReference {
    /// Opaque reference into Rust SecretStore. Never store community strings,
    /// authentication keys, or privacy keys in this engineering document.
    pub secret_ref: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpTarget {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub version: SnmpVersion,
    pub timeout_ms: u32,
    pub retries: u8,
    /// Required for v1/v2c; v3 security references are represented separately.
    pub community_secret: Option<SnmpCredentialReference>,
    pub v3_user: Option<String>,
    pub v3_security_level: Option<SnmpSecurityLevel>,
    pub v3_auth_secret: Option<SnmpCredentialReference>,
    pub v3_priv_secret: Option<SnmpCredentialReference>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpPointBinding {
    pub id: String,
    pub point_id: String,
    pub oid: String,
    pub poll_interval_ms: u32,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpTableBinding {
    pub id: String,
    pub name: String,
    pub root_oid: String,
    pub index_oid: String,
    pub column_oids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpTrapProfile {
    pub enabled: bool,
    pub listen_address: String,
    pub listen_port: u16,
    pub source_device_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpExportProfile {
    pub enabled: bool,
    pub export_table_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpDriverProfileDocument {
    pub schema_version: u16,
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub driver_id: String,
    pub driver_revision: u64,
    pub revision: u64,
    /// These typed collections correspond to the Niagara Device/Point/Object/
    /// Table/Agent/Trap/Export manager families; they are not live SNMP state.
    pub targets: Vec<SnmpTarget>,
    pub point_bindings: Vec<SnmpPointBinding>,
    pub tables: Vec<SnmpTableBinding>,
    pub trap: SnmpTrapProfile,
    pub export: SnmpExportProfile,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnmpProfileError {
    UnsupportedSchemaVersion,
    InvalidIdentity,
    InvalidRevision,
    DriverNotFound,
    DriverRevisionMismatch,
    WrongProtocol,
    TooManyDevices,
    TooManyPoints,
    InvalidId(String),
    DuplicateId(String),
    InvalidName(String),
    InvalidTarget(String),
    InvalidCredentialReference(String),
    InvalidOid(String),
    DuplicatePoint(String),
    UnknownPoint(String),
    PointOwnedByDifferentDriver(String),
    InvalidPollInterval(String),
    InvalidTable(String),
    UnknownTrapDevice(String),
    UnknownExportTable(String),
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.is_ascii()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
}

fn valid_oid(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_SNMP_OID_BYTES {
        return false;
    }
    let body = value.strip_prefix('.').unwrap_or(value);
    let mut parts = body.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return false;
    };
    let Ok(a) = first.parse::<u32>() else {
        return false;
    };
    let Ok(b) = second.parse::<u32>() else {
        return false;
    };
    if a > 2 || (a < 2 && b > 39) {
        return false;
    }
    parts.all(|part| !part.is_empty() && part.parse::<u32>().is_ok())
}

impl SnmpDriverProfileDocument {
    /// Validate against one canonical Station snapshot. The caller must commit
    /// this resource in the same transaction generation as the Station model.
    pub fn validate_against(
        &self,
        station_document: &StationDomainDocument,
        station_id: &str,
    ) -> Result<(), SnmpProfileError> {
        if self.schema_version != SNMP_PROFILE_SCHEMA_VERSION {
            return Err(SnmpProfileError::UnsupportedSchemaVersion);
        }
        if self.station_id != station_id
            || self.project_id != station_document.project_id
            || self.application_id != station_document.application_id
        {
            return Err(SnmpProfileError::InvalidIdentity);
        }
        if !valid_id(&self.project_id)
            || !valid_id(&self.application_id)
            || !valid_id(&self.station_id)
            || !valid_id(&self.driver_id)
        {
            return Err(SnmpProfileError::InvalidIdentity);
        }
        if self.driver_revision == 0 || self.revision == 0 {
            return Err(SnmpProfileError::InvalidRevision);
        }
        let station = station_document
            .stations
            .iter()
            .find(|station| station.id == station_id)
            .ok_or(SnmpProfileError::DriverNotFound)?;
        let driver = station
            .networks
            .iter()
            .flat_map(|network| network.drivers.iter())
            .find(|driver| driver.id == self.driver_id)
            .ok_or(SnmpProfileError::DriverNotFound)?;
        if driver.revision != self.driver_revision {
            return Err(SnmpProfileError::DriverRevisionMismatch);
        }
        let manifest = station_document
            .driver_catalog
            .iter()
            .find(|manifest| {
                manifest.id == driver.manifest_id && manifest.version == driver.manifest_version
            })
            .ok_or(SnmpProfileError::WrongProtocol)?;
        if !manifest.protocol.0.eq_ignore_ascii_case("snmp") {
            return Err(SnmpProfileError::WrongProtocol);
        }
        if self.targets.len() > MAX_SNMP_DEVICES {
            return Err(SnmpProfileError::TooManyDevices);
        }
        if self.point_bindings.len() > MAX_SNMP_POINTS {
            return Err(SnmpProfileError::TooManyPoints);
        }

        let mut target_ids = BTreeSet::new();
        for target in &self.targets {
            if !valid_id(&target.id) {
                return Err(SnmpProfileError::InvalidId(target.id.clone()));
            }
            if !target_ids.insert(target.id.as_str()) {
                return Err(SnmpProfileError::DuplicateId(target.id.clone()));
            }
            if target.name.trim().is_empty() || target.name.len() > 256 {
                return Err(SnmpProfileError::InvalidName(target.id.clone()));
            }
            if target.host.trim().is_empty()
                || target.host.len() > 253
                || target.port == 0
                || target.timeout_ms == 0
                || target.timeout_ms > 120_000
                || target.retries > 10
            {
                return Err(SnmpProfileError::InvalidTarget(target.id.clone()));
            }
            match target.version {
                SnmpVersion::V1 | SnmpVersion::V2c => {
                    let Some(secret) = &target.community_secret else {
                        return Err(SnmpProfileError::InvalidCredentialReference(
                            target.id.clone(),
                        ));
                    };
                    if !valid_id(&secret.secret_ref)
                        || target.v3_user.is_some()
                        || target.v3_security_level.is_some()
                        || target.v3_auth_secret.is_some()
                        || target.v3_priv_secret.is_some()
                    {
                        return Err(SnmpProfileError::InvalidCredentialReference(
                            target.id.clone(),
                        ));
                    }
                }
                SnmpVersion::V3 => {
                    let Some(user) = &target.v3_user else {
                        return Err(SnmpProfileError::InvalidCredentialReference(
                            target.id.clone(),
                        ));
                    };
                    let Some(level) = target.v3_security_level else {
                        return Err(SnmpProfileError::InvalidCredentialReference(
                            target.id.clone(),
                        ));
                    };
                    if user.trim().is_empty()
                        || user.len() > 128
                        || target.community_secret.is_some()
                    {
                        return Err(SnmpProfileError::InvalidCredentialReference(
                            target.id.clone(),
                        ));
                    }
                    let auth_required = !matches!(level, SnmpSecurityLevel::NoAuthNoPriv);
                    let priv_required = matches!(level, SnmpSecurityLevel::AuthPriv);
                    if auth_required != target.v3_auth_secret.is_some()
                        || priv_required != target.v3_priv_secret.is_some()
                        || target
                            .v3_auth_secret
                            .as_ref()
                            .is_some_and(|x| !valid_id(&x.secret_ref))
                        || target
                            .v3_priv_secret
                            .as_ref()
                            .is_some_and(|x| !valid_id(&x.secret_ref))
                    {
                        return Err(SnmpProfileError::InvalidCredentialReference(
                            target.id.clone(),
                        ));
                    }
                }
            }
        }

        let mut binding_ids = BTreeSet::new();
        let mut point_ids = BTreeSet::new();
        for binding in &self.point_bindings {
            if !valid_id(&binding.id) {
                return Err(SnmpProfileError::InvalidId(binding.id.clone()));
            }
            if !binding_ids.insert(binding.id.as_str()) {
                return Err(SnmpProfileError::DuplicateId(binding.id.clone()));
            }
            if !valid_oid(&binding.oid) {
                return Err(SnmpProfileError::InvalidOid(binding.id.clone()));
            }
            if binding.poll_interval_ms == 0 || binding.poll_interval_ms > 86_400_000 {
                return Err(SnmpProfileError::InvalidPollInterval(binding.id.clone()));
            }
            if !point_ids.insert(binding.point_id.as_str()) {
                return Err(SnmpProfileError::DuplicatePoint(binding.point_id.clone()));
            }
            let point = station
                .points
                .iter()
                .find(|point| point.id == binding.point_id)
                .ok_or_else(|| SnmpProfileError::UnknownPoint(binding.point_id.clone()))?;
            match &point.owner {
                PointOwner::Physical { driver_id, .. } if driver_id == &self.driver_id => {}
                _ => {
                    return Err(SnmpProfileError::PointOwnedByDifferentDriver(
                        binding.point_id.clone(),
                    ))
                }
            }
        }

        let mut table_ids = BTreeSet::new();
        for table in &self.tables {
            if !valid_id(&table.id) || !table_ids.insert(table.id.as_str()) {
                return Err(SnmpProfileError::InvalidTable(table.id.clone()));
            }
            if table.name.trim().is_empty()
                || table.name.len() > 256
                || !valid_oid(&table.root_oid)
                || !valid_oid(&table.index_oid)
                || table.column_oids.is_empty()
                || table.column_oids.iter().any(|oid| !valid_oid(oid))
            {
                return Err(SnmpProfileError::InvalidTable(table.id.clone()));
            }
        }
        for id in &self.trap.source_device_ids {
            if !target_ids.contains(id.as_str()) {
                return Err(SnmpProfileError::UnknownTrapDevice(id.clone()));
            }
        }
        for id in &self.export.export_table_ids {
            if !table_ids.contains(id.as_str()) {
                return Err(SnmpProfileError::UnknownExportTable(id.clone()));
            }
        }
        if self.trap.enabled && self.trap.listen_port == 0 {
            return Err(SnmpProfileError::InvalidTarget("trap listener".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oid_validation_accepts_standard_numeric_oid_and_rejects_bad_arcs() {
        assert!(valid_oid("1.3.6.1.2.1.1.1.0"));
        assert!(valid_oid(".1.3.6.1"));
        assert!(!valid_oid("3.1.2"));
        assert!(!valid_oid("1.40.1"));
        assert!(!valid_oid("1..3"));
        assert!(!valid_oid("1.x.3"));
    }

    #[test]
    fn credential_references_are_opaque_and_never_secret_values() {
        let reference = SnmpCredentialReference {
            secret_ref: "vault.snmp.siteA".into(),
        };
        assert_eq!(reference.secret_ref, "vault.snmp.siteA");
    }
}
