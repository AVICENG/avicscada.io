//! Strict, bounded DriverInstance descriptor parsing.
//!
//! This module validates caller-supplied instance metadata only. It does not
//! authorize a profile, create a WorkerSpec, register a process, or acquire
//! hardware resources. Those actions remain Host/Supervisor responsibilities.

use serde_json::Value;
use std::collections::BTreeSet;

pub const MAX_DRIVER_INSTANCE_CONFIG_BYTES: usize = 256 * 1024;
pub const MAX_DRIVER_INSTANCE_CONFIG_DEPTH: usize = 16;
pub const MAX_DRIVER_INSTANCE_CONFIG_NODES: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct DriverInstanceDescriptor {
    pub profile_id: String,
    pub installation_id: String,
    pub project_id: String,
    pub station_id: String,
    pub driver_instance_id: String,
    pub generation: u64,
    pub config_schema_version: u32,
    pub config: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverInstanceDescriptorError {
    InvalidEnvelope,
    UnknownOrMissingField,
    InvalidIdentifier,
    InvalidGeneration,
    InvalidSchemaVersion,
    ConfigMustBeObject,
    ConfigTooLarge,
    ConfigTooDeep,
    ConfigTooComplex,
    SecretMaterialForbidden,
}

impl DriverInstanceDescriptor {
    /// Parse a descriptor from a Host Control payload object.
    ///
    /// Executable, arguments, digest, capabilities, process policy, and
    /// WorkerScope are intentionally absent: the Host derives them from its
    /// immutable trusted profile after this descriptor is validated.
    pub fn parse(value: &Value) -> Result<Self, DriverInstanceDescriptorError> {
        let object = value
            .as_object()
            .ok_or(DriverInstanceDescriptorError::InvalidEnvelope)?;
        const FIELDS: [&str; 8] = [
            "profile_id",
            "installation_id",
            "project_id",
            "station_id",
            "driver_instance_id",
            "generation",
            "config_schema_version",
            "config",
        ];
        if object.len() != FIELDS.len() {
            return Err(DriverInstanceDescriptorError::UnknownOrMissingField);
        }
        if FIELDS.iter().any(|field| !object.contains_key(*field)) {
            return Err(DriverInstanceDescriptorError::UnknownOrMissingField);
        }

        let profile_id = identifier(object.get("profile_id"))?;
        let installation_id = identifier(object.get("installation_id"))?;
        let project_id = identifier(object.get("project_id"))?;
        let station_id = identifier(object.get("station_id"))?;
        let driver_instance_id = identifier(object.get("driver_instance_id"))?;

        let generation = object
            .get("generation")
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
            .ok_or(DriverInstanceDescriptorError::InvalidGeneration)?;
        let config_schema_version = object
            .get("config_schema_version")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
            .ok_or(DriverInstanceDescriptorError::InvalidSchemaVersion)?;

        let config = object
            .get("config")
            .filter(|value| value.is_object())
            .cloned()
            .ok_or(DriverInstanceDescriptorError::ConfigMustBeObject)?;
        let encoded = serde_json::to_vec(&config)
            .map_err(|_| DriverInstanceDescriptorError::ConfigTooLarge)?;
        if encoded.len() > MAX_DRIVER_INSTANCE_CONFIG_BYTES {
            return Err(DriverInstanceDescriptorError::ConfigTooLarge);
        }
        let mut nodes = 0usize;
        validate_config(&config, 0, &mut nodes)?;

        Ok(Self {
            profile_id,
            installation_id,
            project_id,
            station_id,
            driver_instance_id,
            generation,
            config_schema_version,
            config,
        })
    }
}

fn identifier(value: Option<&Value>) -> Result<String, DriverInstanceDescriptorError> {
    value
        .and_then(Value::as_str)
        .filter(|value| {
            !value.trim().is_empty()
                && value.len() <= 128
                && value.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .map(str::to_owned)
        .ok_or(DriverInstanceDescriptorError::InvalidIdentifier)
}

fn normalize_key(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

fn validate_config(
    value: &Value,
    depth: usize,
    nodes: &mut usize,
) -> Result<(), DriverInstanceDescriptorError> {
    if depth > MAX_DRIVER_INSTANCE_CONFIG_DEPTH {
        return Err(DriverInstanceDescriptorError::ConfigTooDeep);
    }
    *nodes += 1;
    if *nodes > MAX_DRIVER_INSTANCE_CONFIG_NODES {
        return Err(DriverInstanceDescriptorError::ConfigTooComplex);
    }

    match value {
        Value::Object(object) => {
            for (key, child) in object {
                let normalized = normalize_key(key);
                let secret_key = [
                    "password", "passwd", "secret", "token", "apikey",
                    "credential", "authorization", "privatekey", "clientkey",
                    "tlskey",
                ]
                .iter()
                .any(|needle| normalized.contains(needle));
                if secret_key {
                    return Err(DriverInstanceDescriptorError::SecretMaterialForbidden);
                }
                validate_config(child, depth + 1, nodes)?;
            }
        }
        Value::Array(items) => {
            for child in items {
                validate_config(child, depth + 1, nodes)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({
            "profile_id": "modbus-rtu-v1",
            "installation_id": "install-01",
            "project_id": "project-01",
            "station_id": "station-01",
            "driver_instance_id": "rtu-boiler-room",
            "generation": 7,
            "config_schema_version": 1,
            "config": {
                "endpoint": "COM4",
                "baud_rate": 19200,
                "parity": "even"
            }
        })
    }

    #[test]
    fn parses_bounded_secret_free_instance_descriptor() {
        let descriptor = DriverInstanceDescriptor::parse(&valid()).unwrap();
        assert_eq!(descriptor.profile_id, "modbus-rtu-v1");
        assert_eq!(descriptor.driver_instance_id, "rtu-boiler-room");
        assert_eq!(descriptor.generation, 7);
        assert_eq!(descriptor.config_schema_version, 1);
    }

    #[test]
    fn rejects_unknown_or_missing_descriptor_fields() {
        let mut value = valid();
        value.as_object_mut().unwrap().insert("executable".into(), json!("C:/evil.exe"));
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::UnknownOrMissingField)
        );
        let mut value = valid();
        value.as_object_mut().unwrap().remove("profile_id");
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::UnknownOrMissingField)
        );
    }

    #[test]
    fn rejects_zero_or_non_integer_generation_and_schema_version() {
        let mut value = valid();
        value["generation"] = json!(0);
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::InvalidGeneration)
        );
        let mut value = valid();
        value["config_schema_version"] = json!(0);
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::InvalidSchemaVersion)
        );
    }

    #[test]
    fn rejects_secret_fields_recursively() {
        let mut value = valid();
        value["config"]["transport"]["tls_client_key"] = json!("private");
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::SecretMaterialForbidden)
        );
    }

    #[test]
    fn rejects_non_object_and_oversized_configuration() {
        let mut value = valid();
        value["config"] = json!([]);
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::ConfigMustBeObject)
        );
        let mut value = valid();
        value["config"] = json!({"blob": "x".repeat(MAX_DRIVER_INSTANCE_CONFIG_BYTES)});
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::ConfigTooLarge)
        );
    }

    #[test]
    fn rejects_excessive_configuration_depth_and_node_count() {
        let mut nested = json!({});
        for _ in 0..=MAX_DRIVER_INSTANCE_CONFIG_DEPTH {
            nested = json!({"next": nested});
        }
        let mut value = valid();
        value["config"] = nested;
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::ConfigTooDeep)
        );

        let mut value = valid();
        value["config"] = json!({"items": vec![0; MAX_DRIVER_INSTANCE_CONFIG_NODES]});
        assert_eq!(
            DriverInstanceDescriptor::parse(&value),
            Err(DriverInstanceDescriptorError::ConfigTooComplex)
        );
    }
}
