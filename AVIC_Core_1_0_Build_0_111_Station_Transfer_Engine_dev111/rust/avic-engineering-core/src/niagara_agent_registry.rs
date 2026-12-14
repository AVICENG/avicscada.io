//! Source-derived Niagara agent/on registry.
//!
//! This catalog preserves Workbench/UX extension bindings from Niagara XML.
//! It discovers candidate extensions for a canonical component type; it does
//! not create Station nodes, map Niagara permissions to AVIC RBAC, or authorize
//! commands. Callers must supply an AVIC authorization decision for every
//! candidate before exposing or executing it.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const EMBEDDED_CATALOG: &str = include_str!("niagara_agent_bindings.json");
const ARCHIVE_PROTOCOL_CATALOG: &str = include_str!("niagara_protocol_agent_bindings.json");
pub const NIAGARA_AGENT_CATALOG_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NiagaraAgentCatalog {
    pub schema_version: u16,
    pub source_catalog_path: String,
    pub source_catalog_blob_sha: String,
    pub description: String,
    pub modules: Vec<NiagaraModuleAgentBindings>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NiagaraModuleAgentBindings {
    pub module_id: String,
    pub vendor: Option<String>,
    pub vendor_version: Option<String>,
    pub source_path: Option<String>,
    pub source_blob_sha: Option<String>,
    pub evidence: String,
    pub bindings: Vec<NiagaraAgentBinding>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NiagaraAgentBinding {
    pub name: String,
    pub class_name: Option<String>,
    pub targets: Vec<String>,
    pub required_permissions: Option<String>,
}

impl NiagaraAgentBinding {
    pub fn stable_id(&self, module_id: &str) -> String {
        format!("{module_id}::{}", self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedAgentBinding<'a> {
    pub module_id: &'a str,
    pub module_version: Option<&'a str>,
    pub source_path: Option<&'a str>,
    pub source_blob_sha: Option<&'a str>,
    pub binding: &'a NiagaraAgentBinding,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NiagaraAgentRegistryError {
    UnsupportedSchemaVersion(u16),
    EmptyModuleId,
    DuplicateModuleId(String),
    EmptyBindingName { module_id: String },
    DuplicateBindingId(String),
    EmptyTarget { binding_id: String },
    InvalidComponentType { binding_id: String, target: String },
}

#[derive(Clone, Debug, Default)]
pub struct NiagaraAgentRegistry {
    catalog: Option<NiagaraAgentCatalog>,
    by_target: BTreeMap<String, Vec<(usize, usize)>>,
}

impl NiagaraAgentRegistry {
    /// Load the source-derived catalog embedded at build time.
    pub fn embedded() -> Result<Self, NiagaraAgentRegistryError> {
        let mut catalog: NiagaraAgentCatalog = serde_json::from_str(EMBEDDED_CATALOG)
            .expect("embedded Niagara agent catalog is valid JSON");
        let archive_catalog: NiagaraAgentCatalog =
            serde_json::from_str(ARCHIVE_PROTOCOL_CATALOG)
                .expect("embedded Niagara protocol archive catalog is valid JSON");
        catalog.modules.extend(archive_catalog.modules);
        Self::from_catalog(catalog)
    }

    pub fn from_catalog(catalog: NiagaraAgentCatalog) -> Result<Self, NiagaraAgentRegistryError> {
        if catalog.schema_version != NIAGARA_AGENT_CATALOG_SCHEMA_VERSION {
            return Err(NiagaraAgentRegistryError::UnsupportedSchemaVersion(
                catalog.schema_version,
            ));
        }

        let mut module_ids = BTreeSet::new();
        let mut binding_ids = BTreeSet::new();
        let mut by_target: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();

        for (module_index, module) in catalog.modules.iter().enumerate() {
            if module.module_id.trim().is_empty() {
                return Err(NiagaraAgentRegistryError::EmptyModuleId);
            }
            if !module_ids.insert(module.module_id.as_str()) {
                return Err(NiagaraAgentRegistryError::DuplicateModuleId(
                    module.module_id.clone(),
                ));
            }

            for (binding_index, binding) in module.bindings.iter().enumerate() {
                if binding.name.trim().is_empty() {
                    return Err(NiagaraAgentRegistryError::EmptyBindingName {
                        module_id: module.module_id.clone(),
                    });
                }
                let binding_id = binding.stable_id(&module.module_id);
                if !binding_ids.insert(binding_id.clone()) {
                    return Err(NiagaraAgentRegistryError::DuplicateBindingId(
                        binding_id.clone(),
                    ));
                }
                for target in &binding.targets {
                    if target.trim().is_empty() {
                        return Err(NiagaraAgentRegistryError::EmptyTarget {
                            binding_id: binding_id.clone(),
                        });
                    }
                    if !valid_component_type_id(target) {
                        return Err(NiagaraAgentRegistryError::InvalidComponentType {
                            binding_id: binding_id.clone(),
                            target: target.clone(),
                        });
                    }
                    by_target
                        .entry(target.clone())
                        .or_default()
                        .push((module_index, binding_index));
                }
            }
        }

        for entries in by_target.values_mut() {
            entries.sort_unstable();
        }

        Ok(Self {
            catalog: Some(catalog),
            by_target,
        })
    }

    /// Return all source-declared candidate extensions for a canonical Niagara
    /// component type. Results may include multiple modules and multiple
    /// managers/editors for the same component.
    pub fn candidates_for_target(&self, component_type_id: &str) -> Vec<ResolvedAgentBinding<'_>> {
        let Some(catalog) = self.catalog.as_ref() else {
            return Vec::new();
        };
        self.by_target
            .get(component_type_id)
            .into_iter()
            .flatten()
            .map(|(module_index, binding_index)| {
                let module = &catalog.modules[*module_index];
                ResolvedAgentBinding {
                    module_id: &module.module_id,
                    module_version: module.vendor_version.as_deref(),
                    source_path: module.source_path.as_deref(),
                    source_blob_sha: module.source_blob_sha.as_deref(),
                    binding: &module.bindings[*binding_index],
                }
            })
            .collect()
    }

    /// Filter candidates through AVIC's authorization service. Niagara's
    /// required_permissions value is provenance only; it is never interpreted
    /// as an AVIC role or grant. Missing/denied AVIC authorization is fail-closed.
    pub fn authorized_for_target<F>(
        &self,
        component_type_id: &str,
        mut authorize: F,
    ) -> Vec<ResolvedAgentBinding<'_>>
    where
        F: FnMut(&ResolvedAgentBinding<'_>) -> bool,
    {
        self.candidates_for_target(component_type_id)
            .into_iter()
            .filter(|candidate| authorize(candidate))
            .collect()
    }

    pub fn module_count(&self) -> usize {
        self.catalog
            .as_ref()
            .map_or(0, |catalog| catalog.modules.len())
    }

    pub fn binding_count(&self) -> usize {
        self.catalog.as_ref().map_or(0, |catalog| {
            catalog
                .modules
                .iter()
                .map(|module| module.bindings.len())
                .sum()
        })
    }
}

fn valid_component_type_id(value: &str) -> bool {
    let Some((module, type_name)) = value.split_once(':') else {
        return false;
    };
    !module.is_empty()
        && !type_name.is_empty()
        && !type_name.contains(':')
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_keeps_multiple_modules_attached_to_one_component() {
        let registry = NiagaraAgentRegistry::embedded().unwrap();
        let candidates = registry.candidates_for_target("bacnet:BacnetNetwork");
        let ids: BTreeSet<String> = candidates
            .iter()
            .map(|candidate| candidate.binding.stable_id(candidate.module_id))
            .collect();

        assert!(ids.contains("bacnet-wb::BacnetDeviceManager"));
        assert!(ids.contains("bacnet-ux::BacnetDeviceUxManager"));
        assert_eq!(registry.module_count(), 11);
        assert_eq!(registry.binding_count(), 138);
    }

    #[test]
    fn one_manager_binding_can_target_multiple_component_types() {
        let registry = NiagaraAgentRegistry::embedded().unwrap();
        let network = registry.candidates_for_target("bacnet:BacnetNetwork");
        let folder = registry.candidates_for_target("bacnet:BacnetDeviceFolder");

        assert!(network.iter().any(|candidate| {
            candidate.binding.name == "BacnetDeviceManager" && candidate.module_id == "bacnet-wb"
        }));
        assert!(folder.iter().any(|candidate| {
            candidate.binding.name == "BacnetDeviceManager" && candidate.module_id == "bacnet-wb"
        }));
    }

    #[test]
    fn shared_export_folder_composes_all_declared_managers() {
        let registry = NiagaraAgentRegistry::embedded().unwrap();
        let candidates = registry.candidates_for_target("bacnet:BacnetExportFolder");
        let names: BTreeSet<&str> = candidates
            .iter()
            .map(|candidate| candidate.binding.name.as_str())
            .collect();

        for expected in [
            "BacnetNiagaraLogExportManager",
            "BacnetFileExportManager",
            "BacnetExportManager",
            "SvoSubordinateManager",
        ] {
            assert!(names.contains(expected), "missing {expected}");
        }
    }

    #[test]
    fn archive_snmp_and_modbus_managers_resolve_to_exact_xml_targets() {
        let registry = NiagaraAgentRegistry::embedded().unwrap();
        let expected = [
            ("snmp:SnmpNetwork", "SnmpDeviceManager", "snmp-wb"),
            ("snmp:SnmpDeviceFolder", "SnmpDeviceManager", "snmp-wb"),
            ("snmp:SnmpTable", "SnmpTableManager", "snmp-wb"),
            ("snmp:SnmpAlarmDeviceExt", "SnmpTrapManager", "snmp-wb"),
            ("modbusTcp:ModbusTcpNetwork", "ModbusTcpDeviceManager", "modbusTcp-wb"),
            ("modbusTcp:ModbusTcpGateway", "ModbusTcpGatewayDeviceManager", "modbusTcp-wb"),
            ("modbusTcpSlave:ModbusTcpSlaveNetwork", "ModbusTcpSlaveDeviceManager", "modbusTcpSlave-wb"),
            ("modbusSlave:ModbusSlaveNetwork", "ModbusSlaveDeviceManager", "modbusSlave-wb"),
            ("modbusCore:ModbusClientPointFolder", "ModbusClientPointManager", "modbusCore-wb"),
            ("modbusCore:ModbusServerPointFolder", "ModbusServerPointManager", "modbusCore-wb"),
            ("modbusAsync:ModbusAsyncNetwork", "ModbusAsyncDeviceManager", "modbusAsync-wb"),
        ];

        for (target, manager, module) in expected {
            let candidates = registry.candidates_for_target(target);
            assert!(
                candidates.iter().any(|candidate| {
                    candidate.binding.name == manager && candidate.module_id == module
                }),
                "missing {module}::{manager} on {target}"
            );
        }
    }

    #[test]
    fn avic_authorization_is_required_for_every_candidate() {
        let registry = NiagaraAgentRegistry::embedded().unwrap();
        let denied = registry.authorized_for_target("bacnet:BacnetNetwork", |_| false);
        assert!(denied.is_empty());

        let allowed = registry.authorized_for_target("bacnet:BacnetNetwork", |candidate| {
            candidate.module_id == "bacnet-wb" && candidate.binding.name == "BacnetDeviceManager"
        });
        assert_eq!(allowed.len(), 1);
        assert_eq!(
            allowed[0].binding.required_permissions.as_deref(),
            Some("W")
        );
    }

    #[test]
    fn unknown_component_types_have_no_synthetic_extensions() {
        let registry = NiagaraAgentRegistry::embedded().unwrap();
        assert!(registry
            .candidates_for_target("bacnet:NotADeclaredType")
            .is_empty());
    }
}
