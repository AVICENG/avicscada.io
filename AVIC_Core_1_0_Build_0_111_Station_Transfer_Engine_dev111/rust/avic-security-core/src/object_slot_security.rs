//! Trusted object/category/slot bindings for Niagara-compatible authorization.
//!
//! The catalog is built from the canonical Rust engineering model. HTTP clients
//! must never be allowed to submit or override these descriptors. This adapter
//! intentionally does not mutate the engineering tree or provide browser-side
//! authorization; the host must construct it from trusted model state.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::niagara_permissions::{
    NiagaraAccessDenied, NiagaraPermissionAction, NiagaraPermissionLevel,
    NiagaraPermissionPolicy,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectSecurityDescriptor {
    pub object_id: String,
    pub category_ids: Vec<String>,
    /// Slot name to Niagara Operator/Admin permission level.
    pub slot_levels: BTreeMap<String, NiagaraPermissionLevel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectCatalogBuildError {
    EmptyObjectId,
    EmptyCategoryId,
    EmptySlotName,
    MissingCategory,
    UnknownCategory,
    DuplicateCategory,
    MissingSlots,
    DuplicateObjectId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectSlotAccessDenied {
    UnknownObject,
    UnknownSlot,
    Policy(NiagaraAccessDenied),
    PolicyCatalogMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectSlotSecurityCatalog {
    categories: crate::niagara_permissions::CategoryCatalog,
    objects: BTreeMap<String, ObjectSecurityDescriptor>,
}

impl ObjectSlotSecurityCatalog {
    /// Build once from a trusted canonical engineering snapshot.
    pub fn new(
        categories: &crate::niagara_permissions::CategoryCatalog,
        descriptors: impl IntoIterator<Item = ObjectSecurityDescriptor>,
    ) -> Result<Self, ObjectCatalogBuildError> {
        let mut objects = BTreeMap::new();
        for descriptor in descriptors {
            if descriptor.object_id.trim().is_empty() {
                return Err(ObjectCatalogBuildError::EmptyObjectId);
            }
            if descriptor.category_ids.is_empty() {
                return Err(ObjectCatalogBuildError::MissingCategory);
            }
            if descriptor.category_ids.iter().any(|id| id.trim().is_empty()) {
                return Err(ObjectCatalogBuildError::EmptyCategoryId);
            }
            let mut unique_categories = BTreeSet::new();
            for category_id in &descriptor.category_ids {
                if !unique_categories.insert(category_id) {
                    return Err(ObjectCatalogBuildError::DuplicateCategory);
                }
                if categories.ancestry(category_id).is_err() {
                    return Err(ObjectCatalogBuildError::UnknownCategory);
                }
            }
            if descriptor.slot_levels.is_empty() {
                return Err(ObjectCatalogBuildError::MissingSlots);
            }
            if descriptor.slot_levels.keys().any(|name| name.trim().is_empty()) {
                return Err(ObjectCatalogBuildError::EmptySlotName);
            }
            let object_id = descriptor.object_id.clone();
            if objects.insert(object_id, descriptor).is_some() {
                return Err(ObjectCatalogBuildError::DuplicateObjectId);
            }
        }
        Ok(Self { categories: categories.clone(), objects })
    }

    /// Authorize a named slot using only the descriptor captured from the
    /// canonical model. Caller-supplied categories or slot levels are not accepted.
    pub fn authorize(
        &self,
        policy: &NiagaraPermissionPolicy,
        role_ids: &BTreeSet<String>,
        object_id: &str,
        slot_name: &str,
        action: NiagaraPermissionAction,
    ) -> Result<(), ObjectSlotAccessDenied> {
        if !policy.uses_category_catalog(&self.categories) {
            return Err(ObjectSlotAccessDenied::PolicyCatalogMismatch);
        }
        let descriptor = self.objects.get(object_id)
            .ok_or(ObjectSlotAccessDenied::UnknownObject)?;
        let level = descriptor.slot_levels.get(slot_name)
            .copied()
            .ok_or(ObjectSlotAccessDenied::UnknownSlot)?;
        policy.authorize_slot(role_ids, &descriptor.category_ids, level, action)
            .map_err(ObjectSlotAccessDenied::Policy)
    }

    pub fn contains_object(&self, object_id: &str) -> bool {
        self.objects.contains_key(object_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::niagara_permissions::{
        CategoryCatalog, CategoryDefinition, NiagaraRoleGrant,
    };

    fn category_catalog() -> CategoryCatalog {
        CategoryCatalog::new([
            CategoryDefinition { id: "components".into(), parent_id: None },
            CategoryDefinition { id: "points".into(), parent_id: Some("components".into()) },
        ]).unwrap()
    }

    fn policy() -> NiagaraPermissionPolicy {
        NiagaraPermissionPolicy::new(category_catalog(), [
            NiagaraRoleGrant {
                role_id: "operator".into(),
                category_id: "components".into(),
                level: NiagaraPermissionLevel::Operator,
                action: NiagaraPermissionAction::Read,
            },
            NiagaraRoleGrant {
                role_id: "engineer".into(),
                category_id: "points".into(),
                level: NiagaraPermissionLevel::Admin,
                action: NiagaraPermissionAction::Write,
            },
        ]).unwrap()
    }

    fn catalog() -> ObjectSlotSecurityCatalog {
        let categories = category_catalog();
        ObjectSlotSecurityCatalog::new(&categories, [ObjectSecurityDescriptor {
            object_id: "station-1/point-1".into(),
            category_ids: vec!["points".into()],
            slot_levels: BTreeMap::from([
                ("value".into(), NiagaraPermissionLevel::Operator),
                ("facets".into(), NiagaraPermissionLevel::Admin),
            ]),
        }]).unwrap()
    }

    fn roles(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn object_category_and_slot_level_are_taken_from_trusted_descriptor() {
        let catalog = catalog();
        let policy = policy();
        assert_eq!(catalog.authorize(&policy, &roles(&["operator"]),
            "station-1/point-1", "value", NiagaraPermissionAction::Read), Ok(()));
        assert_eq!(catalog.authorize(&policy, &roles(&["operator"]),
            "station-1/point-1", "facets", NiagaraPermissionAction::Read),
            Err(ObjectSlotAccessDenied::Policy(NiagaraAccessDenied::MissingGrant)));
    }

    #[test]
    fn admin_role_can_write_operator_slot_but_not_ungranted_admin_slot() {
        let catalog = catalog();
        let policy = policy();
        assert_eq!(catalog.authorize(&policy, &roles(&["engineer"]),
            "station-1/point-1", "value", NiagaraPermissionAction::Write), Ok(()));
        assert_eq!(catalog.authorize(&policy, &roles(&["engineer"]),
            "station-1/point-1", "facets", NiagaraPermissionAction::Invoke),
            Err(ObjectSlotAccessDenied::Policy(NiagaraAccessDenied::MissingGrant)));
    }

    #[test]
    fn unknown_object_and_slot_fail_closed() {
        let catalog = catalog();
        let policy = policy();
        assert_eq!(catalog.authorize(&policy, &roles(&["operator"]),
            "unknown", "value", NiagaraPermissionAction::Read),
            Err(ObjectSlotAccessDenied::UnknownObject));
        assert_eq!(catalog.authorize(&policy, &roles(&["operator"]),
            "station-1/point-1", "unknown", NiagaraPermissionAction::Read),
            Err(ObjectSlotAccessDenied::UnknownSlot));
    }

    #[test]
    fn malformed_descriptors_are_rejected() {
        let categories = category_catalog();
        assert_eq!(ObjectSlotSecurityCatalog::new(&categories, [ObjectSecurityDescriptor {
            object_id: "object".into(),
            category_ids: vec![],
            slot_levels: BTreeMap::from([("value".into(), NiagaraPermissionLevel::Operator)]),
        }]), Err(ObjectCatalogBuildError::MissingCategory));
        assert_eq!(ObjectSlotSecurityCatalog::new(&categories, [ObjectSecurityDescriptor {
            object_id: "object".into(),
            category_ids: vec!["points".into()],
            slot_levels: BTreeMap::new(),
        }]), Err(ObjectCatalogBuildError::MissingSlots));
    }

    #[test]
    fn unknown_and_duplicate_categories_are_rejected() {
        let categories = category_catalog();
        let descriptor = ObjectSecurityDescriptor {
            object_id: "object".into(),
            category_ids: vec!["not-in-catalog".into()],
            slot_levels: BTreeMap::from([("value".into(), NiagaraPermissionLevel::Operator)]),
        };
        assert_eq!(ObjectSlotSecurityCatalog::new(&categories, [descriptor]),
            Err(ObjectCatalogBuildError::UnknownCategory));
        let descriptor = ObjectSecurityDescriptor {
            object_id: "object".into(),
            category_ids: vec!["points".into(), "points".into()],
            slot_levels: BTreeMap::from([("value".into(), NiagaraPermissionLevel::Operator)]),
        };
        assert_eq!(ObjectSlotSecurityCatalog::new(&categories, [descriptor]),
            Err(ObjectCatalogBuildError::DuplicateCategory));
    }

    #[test]
    fn policy_with_different_category_hierarchy_is_rejected() {
        let catalog = catalog();
        let mismatched_categories = CategoryCatalog::new([
            CategoryDefinition { id: "components".into(), parent_id: None },
            CategoryDefinition { id: "points".into(), parent_id: None },
        ]).unwrap();
        let mismatched_policy = NiagaraPermissionPolicy::new(mismatched_categories, [
            NiagaraRoleGrant {
                role_id: "operator".into(),
                category_id: "components".into(),
                level: NiagaraPermissionLevel::Operator,
                action: NiagaraPermissionAction::Read,
            },
        ]).unwrap();
        assert_eq!(
            catalog.authorize(&mismatched_policy, &roles(&["operator"]),
                "station-1/point-1", "value", NiagaraPermissionAction::Read),
            Err(ObjectSlotAccessDenied::PolicyCatalogMismatch)
        );
    }

    #[test]
    fn duplicate_object_descriptors_are_rejected() {
        let descriptor = ObjectSecurityDescriptor {
            object_id: "object".into(),
            category_ids: vec!["points".into()],
            slot_levels: BTreeMap::from([("value".into(), NiagaraPermissionLevel::Operator)]),
        };
        let categories = category_catalog();
        assert_eq!(ObjectSlotSecurityCatalog::new(&categories, [descriptor.clone(), descriptor]),
            Err(ObjectCatalogBuildError::DuplicateObjectId));
    }
}
