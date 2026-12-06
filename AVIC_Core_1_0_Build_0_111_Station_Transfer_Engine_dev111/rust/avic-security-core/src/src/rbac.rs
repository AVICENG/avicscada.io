//! Canonical, scope-aware RBAC domain types and deny-by-default evaluator.
//!
//! This module is intentionally a pure authorization domain slice. It does not
//! persist roles/grants and does not authenticate principals. Callers must
//! supply a principal issued by the trusted Rust authentication boundary.
//! Scope matching is exact. The only explicit cross-scope exception is the
//! installation-scoped `system.admin` permission, which is a deliberate,
//! auditable wildcard and must never be inferred from a username or UI flag.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

const MAX_ID_LENGTH: usize = 128;
const MAX_ROLE_NAME_LENGTH: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionId {
    namespace: String,
    resource: String,
    action: String,
    version: u16,
}

impl PermissionId {
    pub fn new(
        namespace: impl Into<String>,
        resource: impl Into<String>,
        action: impl Into<String>,
        version: u16,
    ) -> Result<Self, RbacError> {
        let value = Self {
            namespace: namespace.into(),
            resource: resource.into(),
            action: action.into(),
            version,
        };
        if version == 0
            || !valid_segment(&value.namespace)
            || !valid_segment(&value.resource)
            || !valid_segment(&value.action)
        {
            return Err(RbacError::InvalidPermissionId);
        }
        Ok(value)
    }

    pub fn system_admin() -> Self {
        Self {
            namespace: "system".to_owned(),
            resource: "admin".to_owned(),
            action: "all".to_owned(),
            version: 1,
        }
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub fn resource(&self) -> &str {
        &self.resource
    }

    pub fn action(&self) -> &str {
        &self.action
    }

    pub fn version(&self) -> u16 {
        self.version
    }

    pub fn as_stable_key(&self) -> String {
        format!(
            "{}.{}.{}@v{}",
            self.namespace, self.resource, self.action, self.version
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoleId(String);

impl RoleId {
    pub fn new(value: impl Into<String>) -> Result<Self, RbacError> {
        let value = value.into();
        if !valid_segment(&value) {
            return Err(RbacError::InvalidRoleId);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleDefinition {
    pub role_id: RoleId,
    pub display_name: String,
    pub revision: u64,
    pub permissions: BTreeSet<PermissionId>,
}

impl RoleDefinition {
    pub fn new(
        role_id: RoleId,
        display_name: impl Into<String>,
        revision: u64,
        permissions: BTreeSet<PermissionId>,
    ) -> Result<Self, RbacError> {
        let display_name = display_name.into();
        if display_name.trim().is_empty()
            || display_name.len() > MAX_ROLE_NAME_LENGTH
            || revision == 0
        {
            return Err(RbacError::InvalidRoleDefinition);
        }
        Ok(Self {
            role_id,
            display_name,
            revision,
            permissions,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum AuthorizationScope {
    Installation,
    Project(String),
    Station(String),
}

impl AuthorizationScope {
    pub fn project(project_id: impl Into<String>) -> Result<Self, RbacError> {
        let id = project_id.into();
        validate_object_id(&id)?;
        Ok(Self::Project(id))
    }

    pub fn station(station_id: impl Into<String>) -> Result<Self, RbacError> {
        let id = station_id.into();
        validate_object_id(&id)?;
        Ok(Self::Station(id))
    }

    fn is_valid(&self) -> bool {
        match self {
            Self::Installation => true,
            Self::Project(id) | Self::Station(id) => validate_object_id(id).is_ok(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleGrant {
    pub grant_id: String,
    pub user_id: String,
    pub role_id: RoleId,
    pub scope: AuthorizationScope,
    pub revision: u64,
    pub granted_by: String,
    pub granted_at_unix: u64,
}

impl RoleGrant {
    pub fn validate(&self) -> Result<(), RbacError> {
        validate_object_id(&self.grant_id)?;
        validate_object_id(&self.user_id)?;
        validate_object_id(&self.granted_by)?;
        if !self.scope.is_valid() || self.revision == 0 {
            return Err(RbacError::InvalidRoleGrant);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedPrincipal {
    user_id: String,
}

impl AuthenticatedPrincipal {
    /// Construct only inside the trusted authentication boundary.
    /// HTTP request fields and UI-provided user IDs must never be used here.
    pub(crate) fn from_authenticated_user(user_id: String) -> Result<Self, RbacError> {
        validate_object_id(&user_id)?;
        Ok(Self { user_id })
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DenyReason {
    InvalidRequest,
    DuplicateRoleDefinition,
    UnknownRole,
    NoMatchingGrant,
    PermissionNotGranted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizationDecision {
    Allow,
    Deny(DenyReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RbacError {
    InvalidPermissionId,
    InvalidRoleId,
    InvalidRoleDefinition,
    InvalidRoleGrant,
    InvalidObjectId,
}

impl fmt::Display for RbacError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for RbacError {}

/// Evaluate one permission at one exact scope.
///
/// No project/station inheritance is inferred. The explicit installation
/// `system.admin` grant is the only wildcard and is intentionally visible
/// in persisted role/grant records. Invalid or ambiguous input denies access.
pub fn authorize(
    principal: &AuthenticatedPrincipal,
    permission: &PermissionId,
    scope: &AuthorizationScope,
    roles: &[RoleDefinition],
    grants: &[RoleGrant],
) -> AuthorizationDecision {
    if !scope.is_valid() || validate_object_id(principal.user_id()).is_err() {
        return AuthorizationDecision::Deny(DenyReason::InvalidRequest);
    }

    let mut role_map = BTreeMap::new();
    for role in roles {
        if role.revision == 0
            || role.display_name.trim().is_empty()
            || role.display_name.len() > MAX_ROLE_NAME_LENGTH
        {
            return AuthorizationDecision::Deny(DenyReason::InvalidRequest);
        }
        if role_map.insert(role.role_id.clone(), role).is_some() {
            return AuthorizationDecision::Deny(DenyReason::DuplicateRoleDefinition);
        }
    }

    let mut matching_grant = false;
    for grant in grants {
        if grant.validate().is_err() {
            return AuthorizationDecision::Deny(DenyReason::InvalidRequest);
        }
        if grant.user_id != principal.user_id() {
            continue;
        }
        let Some(role) = role_map.get(&grant.role_id) else {
            return AuthorizationDecision::Deny(DenyReason::UnknownRole);
        };
        let is_explicit_system_admin = grant.scope == AuthorizationScope::Installation
            && role.permissions.contains(&PermissionId::system_admin());
        let exact_scope = grant.scope == *scope;
        if exact_scope || is_explicit_system_admin {
            matching_grant = true;
            if role.permissions.contains(permission) || is_explicit_system_admin {
                return AuthorizationDecision::Allow;
            }
        }
    }

    if matching_grant {
        AuthorizationDecision::Deny(DenyReason::PermissionNotGranted)
    } else {
        AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
    }
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_LENGTH
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn validate_object_id(value: &str) -> Result<(), RbacError> {
    if value.is_empty()
        || value.len() > MAX_ID_LENGTH
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(RbacError::InvalidObjectId);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permission() -> PermissionId {
        PermissionId::new("engineering", "tree", "read", 1).unwrap()
    }

    fn principal(user_id: &str) -> AuthenticatedPrincipal {
        AuthenticatedPrincipal::from_authenticated_user(user_id.to_owned()).unwrap()
    }

    fn role(id: &str, permissions: &[PermissionId]) -> RoleDefinition {
        RoleDefinition::new(
            RoleId::new(id).unwrap(),
            format!("Role {id}"),
            1,
            permissions.iter().cloned().collect(),
        )
        .unwrap()
    }

    fn grant(user_id: &str, role_id: &str, scope: AuthorizationScope) -> RoleGrant {
        RoleGrant {
            grant_id: "grant-01".to_owned(),
            user_id: user_id.to_owned(),
            role_id: RoleId::new(role_id).unwrap(),
            scope,
            revision: 1,
            granted_by: "installer-01".to_owned(),
            granted_at_unix: 100,
        }
    }

    #[test]
    fn permission_ids_are_typed_versioned_and_stable() {
        let id = permission();
        assert_eq!(id.as_stable_key(), "engineering.tree.read@v1");
        assert_eq!(id.version(), 1);
        assert!(PermissionId::new("Engineering", "tree", "read", 1).is_err());
        assert!(PermissionId::new("engineering", "tree", "read", 0).is_err());
    }

    #[test]
    fn role_ids_reject_unstable_or_unsafe_values() {
        assert!(RoleId::new("project-engineer").is_ok());
        assert!(RoleId::new("Project Engineer").is_err());
        assert!(RoleId::new("../admin").is_err());
    }

    #[test]
    fn exact_project_grant_allows_only_matching_project() {
        let principal = principal("user-01");
        let roles = [role("engineer", &[permission()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Allow
        );
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::project("project-b").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn project_grant_does_not_implicitly_grant_station_scope() {
        let principal = principal("user-01");
        let roles = [role("engineer", &[permission()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::station("station-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn station_grant_does_not_leak_to_sibling_station() {
        let principal = principal("user-01");
        let roles = [role("operator", &[permission()])];
        let grants = [grant(
            "user-01",
            "operator",
            AuthorizationScope::station("station-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::station("station-b").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn permission_without_matching_scope_is_denied() {
        let principal = principal("user-01");
        let roles = [role("engineer", &[permission()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        let other = PermissionId::new("engineering", "tree", "write", 1).unwrap();
        assert_eq!(
            authorize(
                &principal,
                &other,
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::PermissionNotGranted)
        );
    }

    #[test]
    fn user_cannot_use_another_users_grant() {
        let principal = principal("user-02");
        let roles = [role("engineer", &[permission()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn installation_admin_wildcard_must_be_an_explicit_grant() {
        let principal = principal("user-01");
        let roles = [role("system-admin", &[PermissionId::system_admin()])];
        let grants = [grant(
            "user-01",
            "system-admin",
            AuthorizationScope::Installation,
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::station("station-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Allow
        );
    }

    #[test]
    fn system_admin_permission_on_project_scope_is_not_a_wildcard() {
        let principal = principal("user-01");
        let roles = [role("bad-admin", &[PermissionId::system_admin()])];
        let grants = [grant(
            "user-01",
            "bad-admin",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::station("station-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn unknown_role_and_duplicate_role_definitions_fail_closed() {
        let principal = principal("user-01");
        let grants = [grant(
            "user-01",
            "missing-role",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::project("project-a").unwrap(),
                &[],
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::UnknownRole)
        );
        let duplicate = role("engineer", &[permission()]);
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::project("project-a").unwrap(),
                &[duplicate.clone(), duplicate],
                &[]
            ),
            AuthorizationDecision::Deny(DenyReason::DuplicateRoleDefinition)
        );
    }

    #[test]
    fn malformed_grants_and_invalid_scope_fail_closed() {
        let principal = principal("user-01");
        let roles = [role("engineer", &[permission()])];
        let mut bad = grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        );
        bad.revision = 0;
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &[bad]
            ),
            AuthorizationDecision::Deny(DenyReason::InvalidRequest)
        );
    }

    #[test]
    fn installation_scope_does_not_inherit_to_project_without_admin_wildcard() {
        let principal = principal("user-01");
        let roles = [role("install-reader", &[permission()])];
        let grants = [grant(
            "user-01",
            "install-reader",
            AuthorizationScope::Installation,
        )];
        assert_eq!(
            authorize(
                &principal,
                &permission(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }
}
