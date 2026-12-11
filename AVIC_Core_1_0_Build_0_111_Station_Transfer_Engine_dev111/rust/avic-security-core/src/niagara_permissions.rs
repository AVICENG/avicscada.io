//! Niagara-aligned category and slot permission evaluation.
//!
//! The canonical engineering model supplies an object's assigned category IDs
//! and the slot's Operator/Admin security level. This module validates category
//! inheritance and evaluates the six independent level/action capabilities.
//! Grants from multiple roles are combined with OR semantics, matching the
//! Niagara Station role model. Explicit AVIC deny policies remain a separate,
//! opt-in policy layer and are not silently mixed into this compatibility model.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NiagaraPermissionLevel { Operator, Admin }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NiagaraPermissionAction { Read, Write, Invoke }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CategoryDefinition { pub id: String, pub parent_id: Option<String> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CategoryBuildError { EmptyId, DuplicateId, MissingParent, Cycle }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryCatalog { categories: BTreeMap<String, Option<String>> }

impl CategoryCatalog {
    pub fn new(definitions: impl IntoIterator<Item = CategoryDefinition>) -> Result<Self, CategoryBuildError> {
        let mut categories = BTreeMap::new();
        for definition in definitions {
            if definition.id.trim().is_empty()
                || definition.parent_id.as_deref().is_some_and(|id| id.trim().is_empty()) {
                return Err(CategoryBuildError::EmptyId);
            }
            if categories.insert(definition.id, definition.parent_id).is_some() {
                return Err(CategoryBuildError::DuplicateId);
            }
        }
        for parent in categories.values().flatten() {
            if !categories.contains_key(parent) { return Err(CategoryBuildError::MissingParent); }
        }
        let catalog = Self { categories };
        for category_id in catalog.categories.keys() { catalog.ancestry(category_id)?; }
        Ok(catalog)
    }

    /// Returns category IDs from the root category through the assigned category.
    pub fn ancestry(&self, category_id: &str) -> Result<Vec<String>, CategoryBuildError> {
        let mut chain = Vec::new();
        let mut current = Some(category_id);
        let mut visited = BTreeSet::new();
        while let Some(id) = current {
            if !visited.insert(id.to_owned()) { return Err(CategoryBuildError::Cycle); }
            let parent = self.categories.get(id).ok_or(CategoryBuildError::MissingParent)?;
            chain.push(id.to_owned());
            current = parent.as_deref();
        }
        chain.reverse();
        Ok(chain)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraRoleGrant {
    pub role_id: String,
    pub category_id: String,
    pub level: NiagaraPermissionLevel,
    pub action: NiagaraPermissionAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraPolicyBuildError { EmptyRoleId, EmptyCategoryId, UnknownCategory }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraAccessDenied { MissingGrant, UnknownObjectCategory }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NiagaraPermissionPolicy { catalog: CategoryCatalog, grants: Vec<NiagaraRoleGrant> }

impl NiagaraPermissionPolicy {
    /// Ensure object descriptors and role grants use the exact same trusted category hierarchy.
    pub fn uses_category_catalog(&self, catalog: &CategoryCatalog) -> bool {
        self.catalog == *catalog
    }

    pub fn new(
        catalog: CategoryCatalog,
        grants: impl IntoIterator<Item = NiagaraRoleGrant>,
    ) -> Result<Self, NiagaraPolicyBuildError> {
        let mut validated = Vec::new();
        for grant in grants {
            if grant.role_id.trim().is_empty() { return Err(NiagaraPolicyBuildError::EmptyRoleId); }
            if grant.category_id.trim().is_empty() { return Err(NiagaraPolicyBuildError::EmptyCategoryId); }
            if !catalog.categories.contains_key(&grant.category_id) {
                return Err(NiagaraPolicyBuildError::UnknownCategory);
            }
            validated.push(grant);
        }
        Ok(Self { catalog, grants: validated })
    }

    /// Object categories must come from the trusted canonical component model,
    /// never from browser-supplied request fields.
    pub fn authorize_slot(
        &self,
        role_ids: &BTreeSet<String>,
        object_categories: &[String],
        slot_level: NiagaraPermissionLevel,
        action: NiagaraPermissionAction,
    ) -> Result<(), NiagaraAccessDenied> {
        if role_ids.is_empty() || object_categories.is_empty() {
            return Err(NiagaraAccessDenied::MissingGrant);
        }
        let mut inherited_categories = BTreeSet::new();
        for category_id in object_categories {
            let ancestry = self.catalog.ancestry(category_id)
                .map_err(|_| NiagaraAccessDenied::UnknownObjectCategory)?;
            inherited_categories.extend(ancestry);
        }
        let allowed = self.grants.iter().any(|grant| {
            if !role_ids.contains(&grant.role_id)
                || !inherited_categories.contains(&grant.category_id)
            {
                return false;
            }

            // Niagara's Admin capability includes the corresponding Operator
            // capability. Admin Write also includes Read at both levels.
            let level_matches = grant.level == slot_level
                || grant.level == NiagaraPermissionLevel::Admin
                    && slot_level == NiagaraPermissionLevel::Operator;
            let action_matches = grant.action == action
                || grant.level == NiagaraPermissionLevel::Admin
                    && grant.action == NiagaraPermissionAction::Write
                    && action == NiagaraPermissionAction::Read;
            level_matches && action_matches
        });
        if allowed { Ok(()) } else { Err(NiagaraAccessDenied::MissingGrant) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> CategoryCatalog {
        CategoryCatalog::new([
            CategoryDefinition { id: "components".into(), parent_id: None },
            CategoryDefinition { id: "points".into(), parent_id: Some("components".into()) },
            CategoryDefinition { id: "alarms".into(), parent_id: Some("components".into()) },
        ]).unwrap()
    }
    fn grant(role: &str, category: &str, level: NiagaraPermissionLevel,
        action: NiagaraPermissionAction) -> NiagaraRoleGrant {
        NiagaraRoleGrant { role_id: role.into(), category_id: category.into(), level, action }
    }
    fn roles(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parent_category_grant_is_inherited_by_child_category() {
        let policy = NiagaraPermissionPolicy::new(catalog(), [grant("operator", "components",
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Read)]).unwrap();
        assert_eq!(policy.authorize_slot(&roles(&["operator"]), &["points".into()],
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Read), Ok(()));
    }

    #[test]
    fn admin_permission_includes_corresponding_operator_permission() {
        let policy = NiagaraPermissionPolicy::new(catalog(), [grant("engineer", "points",
            NiagaraPermissionLevel::Admin, NiagaraPermissionAction::Write)]).unwrap();
        assert_eq!(policy.authorize_slot(&roles(&["engineer"]), &["points".into()],
            NiagaraPermissionLevel::Admin, NiagaraPermissionAction::Write), Ok(()));
        assert_eq!(policy.authorize_slot(&roles(&["engineer"]), &["points".into()],
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Write), Ok(()));
    }

    #[test]
    fn six_level_action_capabilities_are_independent() {
        let policy = NiagaraPermissionPolicy::new(catalog(), [grant("operator", "points",
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Write)]).unwrap();
        for action in [NiagaraPermissionAction::Read, NiagaraPermissionAction::Invoke] {
            assert_eq!(policy.authorize_slot(&roles(&["operator"]), &["points".into()],
                NiagaraPermissionLevel::Operator, action), Err(NiagaraAccessDenied::MissingGrant));
        }
        assert_eq!(policy.authorize_slot(&roles(&["operator"]), &["points".into()],
            NiagaraPermissionLevel::Admin, NiagaraPermissionAction::Write),
            Err(NiagaraAccessDenied::MissingGrant));
    }

    #[test]
    fn multiple_roles_combine_with_or_semantics() {
        let policy = NiagaraPermissionPolicy::new(catalog(), [
            grant("viewer", "points", NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Read),
            grant("operator", "points", NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Write),
        ]).unwrap();
        assert_eq!(policy.authorize_slot(&roles(&["viewer", "operator"]), &["points".into()],
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Read), Ok(()));
        assert_eq!(policy.authorize_slot(&roles(&["viewer", "operator"]), &["points".into()],
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Write), Ok(()));
    }

    #[test]
    fn categories_do_not_leak_permissions_to_siblings() {
        let policy = NiagaraPermissionPolicy::new(catalog(), [grant("operator", "points",
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Read)]).unwrap();
        assert_eq!(policy.authorize_slot(&roles(&["operator"]), &["alarms".into()],
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Read),
            Err(NiagaraAccessDenied::MissingGrant));
    }

    #[test]
    fn malformed_category_hierarchies_fail_closed() {
        assert_eq!(CategoryCatalog::new([
            CategoryDefinition { id: "a".into(), parent_id: Some("b".into()) },
            CategoryDefinition { id: "b".into(), parent_id: Some("a".into()) },
        ]), Err(CategoryBuildError::Cycle));
        assert_eq!(CategoryCatalog::new([
            CategoryDefinition { id: "a".into(), parent_id: Some("missing".into()) },
        ]), Err(CategoryBuildError::MissingParent));
    }

    #[test]
    fn unknown_object_category_fails_closed() {
        let policy = NiagaraPermissionPolicy::new(catalog(), []).unwrap();
        assert_eq!(policy.authorize_slot(&roles(&["operator"]), &["unknown".into()],
            NiagaraPermissionLevel::Operator, NiagaraPermissionAction::Read),
            Err(NiagaraAccessDenied::UnknownObjectCategory));
    }
}
