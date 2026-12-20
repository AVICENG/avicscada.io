//! BACnet Config Manager semantics recovered from bacnet-wb.jar.
//! Evidence: BBacnetConfigManager Model/Learn/Controller/State and
//! BDiscoveryConfig. This is an AVIC-native contract, not a Java bridge.

pub const BACNET_CONFIG_FOLDER_TYPE: &str = "bacnet:BacnetConfigFolder";
pub const BACNET_CONFIG_EXCLUDED_NEW_TYPE: &str = "bacnet:BacnetDeviceObject";
pub const MAX_CONFIG_TYPE_SPECS_BYTES: usize = 16 * 1024;
pub const MAX_CONFIG_TYPES: usize = 256;
pub const MAX_CONFIG_TYPE_SPEC_BYTES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetConfigObjectIdentity {
    pub object_type: u16,
    pub object_instance: u32,
}

impl BacnetConfigObjectIdentity {
    pub fn validate(&self) -> bool {
        self.object_type <= 1023 && self.object_instance <= 4_194_303
    }

    pub fn matches_existing(&self, existing: &Self) -> bool {
        self == existing
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetConfigContractError {
    TypeSpecsTooLarge,
    TooManyTypes,
    EmptyTypeSpec,
    TypeSpecTooLarge,
    InvalidTypeSpec,
}

/// Niagara reads the device extension's semicolon-delimited configTypes,
/// resolves each BTypeSpec, and excludes BacnetDeviceObject. Preserve order.
pub fn bacnet_config_new_types(type_specs: &str) -> Result<Vec<String>, BacnetConfigContractError> {
    if type_specs.len() > MAX_CONFIG_TYPE_SPECS_BYTES {
        return Err(BacnetConfigContractError::TypeSpecsTooLarge);
    }
    if type_specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for spec in type_specs.split(';') {
        if spec.is_empty() {
            return Err(BacnetConfigContractError::EmptyTypeSpec);
        }
        if spec.len() > MAX_CONFIG_TYPE_SPEC_BYTES {
            return Err(BacnetConfigContractError::TypeSpecTooLarge);
        }
        let mut parts = spec.split(':');
        let module = parts.next().unwrap_or_default();
        let type_name = parts.next().unwrap_or_default();
        if parts.next().is_some()
            || module.is_empty()
            || type_name.is_empty()
            || !module
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !type_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(BacnetConfigContractError::InvalidTypeSpec);
        }
        if spec == BACNET_CONFIG_EXCLUDED_NEW_TYPE {
            continue;
        }
        if !result.iter().any(|existing| existing == spec) {
            result.push(spec.to_owned());
            if result.len() > MAX_CONFIG_TYPES {
                return Err(BacnetConfigContractError::TooManyTypes);
            }
        }
    }
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetConfigLearnRecord {
    pub object_name: String,
    pub object_id: BacnetConfigObjectIdentity,
    /// Semicolon-delimited Niagara type specifications offered for this row.
    pub type_specs: String,
}

impl BacnetConfigLearnRecord {
    pub fn validate(&self) -> bool {
        !self.object_name.trim().is_empty()
            && self.object_name.len() <= 512
            && self.object_id.validate()
            && bacnet_config_new_types(&self.type_specs)
                .map(|types| !types.is_empty())
                .unwrap_or(false)
    }

    pub fn offered_types(&self) -> Result<Vec<String>, BacnetConfigContractError> {
        bacnet_config_new_types(&self.type_specs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_model_excludes_device_object_and_preserves_supported_type_order() {
        assert_eq!(
            bacnet_config_new_types(
                "bacnet:BacnetAnalogInput;bacnet:BacnetDeviceObject;bacnet:BacnetSchedule"
            )
            .unwrap(),
            ["bacnet:BacnetAnalogInput", "bacnet:BacnetSchedule"]
        );
    }

    #[test]
    fn config_model_rejects_malformed_or_oversized_type_specs() {
        assert_eq!(
            bacnet_config_new_types("bacnet:BacnetAnalogInput;;bacnet:BacnetSchedule"),
            Err(BacnetConfigContractError::EmptyTypeSpec)
        );
        assert_eq!(
            bacnet_config_new_types("bad-type"),
            Err(BacnetConfigContractError::InvalidTypeSpec)
        );
        assert_eq!(
            bacnet_config_new_types(&"x".repeat(MAX_CONFIG_TYPE_SPECS_BYTES + 1)),
            Err(BacnetConfigContractError::TypeSpecsTooLarge)
        );
    }

    #[test]
    fn learned_config_identity_is_object_identifier_not_display_name() {
        let identity = BacnetConfigObjectIdentity {
            object_type: 17,
            object_instance: 42,
        };
        assert!(identity.validate());
        assert!(identity.matches_existing(&identity));
        assert!(!identity.matches_existing(&BacnetConfigObjectIdentity {
            object_type: 17,
            object_instance: 43,
        }));
    }

    #[test]
    fn config_learn_requires_valid_object_and_at_least_one_offered_type() {
        let record = BacnetConfigLearnRecord {
            object_name: "AHU-1".into(),
            object_id: BacnetConfigObjectIdentity {
                object_type: 17,
                object_instance: 42,
            },
            type_specs: "bacnet:BacnetSchedule".into(),
        };
        assert!(record.validate());
        let unsupported = BacnetConfigLearnRecord {
            type_specs: "bacnet:BacnetDeviceObject".into(),
            ..record
        };
        assert!(!unsupported.validate());
    }
}
