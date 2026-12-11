//! Niagara-style object and slot permission evaluation.
//!
//! Categories provide reusable role grants; object grants may target an exact
//! object or an ancestor in the caller-supplied canonical hierarchy. Explicit
//! denies override every matching allow. Read, Write and Invoke are independent
//! capabilities: no capability implicitly grants another.

use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ObjectPermissionLevel {
    Read,
    Write,
    Invoke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantEffect {
    Allow,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectPermissionGrant {
    pub role_id: String,
    pub category_id: String,
    /// None grants this permission to every object in the category.
    /// Some(id) targets that object and its descendants.
    pub object_id: Option<String>,
    pub level: ObjectPermissionLevel,
    pub effect: GrantEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyBuildError {
    EmptyRoleId,
    EmptyCategoryId,
    EmptyObjectId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectAccessDenied {
    MissingGrant,
    ExplicitDeny,
}

/// Immutable policy snapshot. Construct it from trusted persisted role grants;
/// never from role names or permission claims supplied by a browser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectPermissionPolicy {
    grants: Vec<ObjectPermissionGrant>,
}

impl ObjectPermissionPolicy {
    pub fn new(
        grants: impl IntoIterator<Item = ObjectPermissionGrant>,
    ) -> Result<Self, PolicyBuildError> {
        let mut validated = Vec::new();
        for grant in grants {
            if grant.role_id.trim().is_empty() {
                return Err(PolicyBuildError::EmptyRoleId);
            }
            if grant.category_id.trim().is_empty() {
                return Err(PolicyBuildError::EmptyCategoryId);
            }
            if grant
                .object_id
                .as_deref()
                .is_some_and(|id| id.trim().is_empty())
            {
                return Err(PolicyBuildError::EmptyObjectId);
            }
            validated.push(grant);
        }
        Ok(Self { grants: validated })
    }

    /// Evaluate access to one canonical object.
    ///
    /// `ancestor_ids` must be supplied root-first by the trusted engineering
    /// model. The exact object is always included automatically. A grant on
    /// an ancestor is inherited by descendants; category grants apply to all
    /// objects in that category. Any matching Deny wins over all Allows.
    pub fn authorize(
        &self,
        role_ids: &BTreeSet<String>,
        category_id: &str,
        object_id: &str,
        ancestor_ids: &[String],
        requested: ObjectPermissionLevel,
    ) -> Result<(), ObjectAccessDenied> {
        if role_ids.is_empty() || category_id.trim().is_empty() || object_id.trim().is_empty() {
            return Err(ObjectAccessDenied::MissingGrant);
        }

        let target_ids: BTreeSet<&str> = ancestor_ids
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(object_id))
            .collect();

        let mut allowed = false;
        for grant in &self.grants {
            if !role_ids.contains(&grant.role_id)
                || grant.category_id != category_id
                || grant.level != requested
            {
                continue;
            }

            let applies = grant
                .object_id
                .as_deref()
                .is_none_or(|target| target_ids.contains(target));
            if !applies {
                continue;
            }

            match grant.effect {
                GrantEffect::Deny => return Err(ObjectAccessDenied::ExplicitDeny),
                GrantEffect::Allow => allowed = true,
            }
        }

        if allowed {
            Ok(())
        } else {
            Err(ObjectAccessDenied::MissingGrant)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(
        role: &str,
        category: &str,
        object: Option<&str>,
        level: ObjectPermissionLevel,
        effect: GrantEffect,
    ) -> ObjectPermissionGrant {
        ObjectPermissionGrant {
            role_id: role.into(),
            category_id: category.into(),
            object_id: object.map(str::to_owned),
            level,
            effect,
        }
    }

    fn roles(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn category_grant_applies_to_every_object_in_that_category() {
        let policy = ObjectPermissionPolicy::new([grant(
            "operator",
            "points",
            None,
            ObjectPermissionLevel::Read,
            GrantEffect::Allow,
        )])
        .unwrap();
        assert_eq!(
            policy.authorize(
                &roles(&["operator"]),
                "points",
                "station-a/point/temp",
                &["project-a".into(), "station-a".into()],
                ObjectPermissionLevel::Read,
            ),
            Ok(())
        );
    }

    #[test]
    fn ancestor_grant_is_inherited_by_descendant_objects() {
        let policy = ObjectPermissionPolicy::new([grant(
            "engineer",
            "points",
            Some("station-a"),
            ObjectPermissionLevel::Write,
            GrantEffect::Allow,
        )])
        .unwrap();
        assert_eq!(
            policy.authorize(
                &roles(&["engineer"]),
                "points",
                "station-a/point/temp",
                &["project-a".into(), "station-a".into()],
                ObjectPermissionLevel::Write,
            ),
            Ok(())
        );
    }

    #[test]
    fn explicit_child_deny_overrides_inherited_allow() {
        let policy = ObjectPermissionPolicy::new([
            grant(
                "operator",
                "points",
                Some("station-a"),
                ObjectPermissionLevel::Read,
                GrantEffect::Allow,
            ),
            grant(
                "operator",
                "points",
                Some("station-a/point/critical"),
                ObjectPermissionLevel::Read,
                GrantEffect::Deny,
            ),
        ])
        .unwrap();
        assert_eq!(
            policy.authorize(
                &roles(&["operator"]),
                "points",
                "station-a/point/critical",
                &["project-a".into(), "station-a".into()],
                ObjectPermissionLevel::Read,
            ),
            Err(ObjectAccessDenied::ExplicitDeny)
        );
    }

    #[test]
    fn write_does_not_implicitly_grant_read_or_invoke() {
        let policy = ObjectPermissionPolicy::new([grant(
            "engineer",
            "points",
            None,
            ObjectPermissionLevel::Write,
            GrantEffect::Allow,
        )])
        .unwrap();
        for level in [ObjectPermissionLevel::Read, ObjectPermissionLevel::Invoke] {
            assert_eq!(
                policy.authorize(&roles(&["engineer"]), "points", "point-a", &[], level),
                Err(ObjectAccessDenied::MissingGrant)
            );
        }
        assert_eq!(
            policy.authorize(
                &roles(&["engineer"]),
                "points",
                "point-a",
                &[],
                ObjectPermissionLevel::Write,
            ),
            Ok(())
        );
    }

    #[test]
    fn grants_do_not_cross_roles_or_categories() {
        let policy = ObjectPermissionPolicy::new([grant(
            "operator",
            "points",
            None,
            ObjectPermissionLevel::Read,
            GrantEffect::Allow,
        )])
        .unwrap();
        assert_eq!(
            policy.authorize(&roles(&["viewer"]), "points", "point-a", &[], ObjectPermissionLevel::Read),
            Err(ObjectAccessDenied::MissingGrant)
        );
        assert_eq!(
            policy.authorize(&roles(&["operator"]), "alarms", "point-a", &[], ObjectPermissionLevel::Read),
            Err(ObjectAccessDenied::MissingGrant)
        );
    }

    #[test]
    fn invalid_empty_grant_identifiers_are_rejected() {
        assert_eq!(
            ObjectPermissionPolicy::new([grant(
                " ",
                "points",
                None,
                ObjectPermissionLevel::Read,
                GrantEffect::Allow,
            )]),
            Err(PolicyBuildError::EmptyRoleId)
        );
        assert_eq!(
            ObjectPermissionPolicy::new([grant(
                "operator",
                "points",
                Some(" "),
                ObjectPermissionLevel::Read,
                GrantEffect::Allow,
            )]),
            Err(PolicyBuildError::EmptyObjectId)
        );
    }
}
