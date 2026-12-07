//! Canonical scoped RBAC types and deny-by-default evaluator.
//!
//! Pure domain logic only: persistence, grant mutation, authentication and audit
//! are separate slices. Callers must supply a principal from trusted Rust auth.
//! Scope matching is exact; only an explicit installation system.admin grant
//! is a deliberate wildcard across project/station scopes.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

const MAX_ID: usize = 128;
const MAX_ROLE_NAME: usize = 128;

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
            namespace: "system".into(),
            resource: "admin".into(),
            action: "all".into(),
            version: 1,
        }
    }

    pub fn as_stable_key(&self) -> String {
        format!(
            "{}.{}.{}@v{}",
            self.namespace, self.resource, self.action, self.version
        )
    }

    fn is_valid(&self) -> bool {
        self.version > 0
            && valid_segment(&self.namespace)
            && valid_segment(&self.resource)
            && valid_segment(&self.action)
    }

    pub fn version(&self) -> u16 {
        self.version
    }

    pub(crate) fn namespace(&self) -> &str {
        &self.namespace
    }

    pub(crate) fn resource(&self) -> &str {
        &self.resource
    }

    pub(crate) fn action(&self) -> &str {
        &self.action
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

    fn is_valid(&self) -> bool {
        valid_segment(&self.0)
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
        if display_name.trim().is_empty() || display_name.len() > MAX_ROLE_NAME || revision == 0 {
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
    pub fn project(id: impl Into<String>) -> Result<Self, RbacError> {
        let id = id.into();
        validate_object_id(&id)?;
        Ok(Self::Project(id))
    }

    pub fn station(id: impl Into<String>) -> Result<Self, RbacError> {
        let id = id.into();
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
        if !self.role_id.is_valid() || self.revision == 0 || !self.scope.is_valid() {
            return Err(RbacError::InvalidRoleGrant);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedPrincipal {
    user_id: String,
    user_auth_epoch: u64,
}

impl AuthenticatedPrincipal {
    /// Restricted to the crate's trusted authentication composition.
    /// Never construct a principal from HTTP request fields or UI state.
    #[allow(dead_code)] // Reserved for the trusted Rust authentication adapter.
    pub(crate) fn from_authenticated_user(
        user_id: String,
        user_auth_epoch: u64,
    ) -> Result<Self, RbacError> {
        validate_object_id(&user_id)?;
        if user_auth_epoch == 0 {
            return Err(RbacError::InvalidPrincipal);
        }
        Ok(Self {
            user_id,
            user_auth_epoch,
        })
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    pub fn user_auth_epoch(&self) -> u64 {
        self.user_auth_epoch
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
    InvalidPrincipal,
}

impl fmt::Display for RbacError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for RbacError {}

/// Evaluate one permission at one scope. Invalid/ambiguous input denies.
/// There is no implicit inheritance between Installation, Project and Station.
/// An explicit installation-scoped system.admin permission is the only wildcard.
pub fn authorize(
    principal: &AuthenticatedPrincipal,
    permission: &PermissionId,
    scope: &AuthorizationScope,
    roles: &[RoleDefinition],
    grants: &[RoleGrant],
) -> AuthorizationDecision {
    if !permission.is_valid()
        || !scope.is_valid()
        || validate_object_id(principal.user_id()).is_err()
    {
        return AuthorizationDecision::Deny(DenyReason::InvalidRequest);
    }

    let mut role_map = BTreeMap::new();
    for role in roles {
        if !role.role_id.is_valid()
            || role.revision == 0
            || role.display_name.trim().is_empty()
            || role.display_name.len() > MAX_ROLE_NAME
            || role
                .permissions
                .iter()
                .any(|permission| !permission.is_valid())
        {
            return AuthorizationDecision::Deny(DenyReason::InvalidRequest);
        }
        if role_map.insert(role.role_id.clone(), role).is_some() {
            return AuthorizationDecision::Deny(DenyReason::DuplicateRoleDefinition);
        }
    }

    let mut matching_grant = false;
    let mut permission_allowed = false;
    let mut grant_ids = BTreeSet::new();
    for grant in grants {
        if grant.validate().is_err() || !grant_ids.insert(grant.grant_id.as_str()) {
            return AuthorizationDecision::Deny(DenyReason::InvalidRequest);
        }
        if grant.user_id != principal.user_id() {
            continue;
        }
        let Some(role) = role_map.get(&grant.role_id) else {
            return AuthorizationDecision::Deny(DenyReason::UnknownRole);
        };
        let declares_system_admin = role.permissions.contains(&PermissionId::system_admin());
        if declares_system_admin && grant.scope != AuthorizationScope::Installation {
            return AuthorizationDecision::Deny(DenyReason::InvalidRequest);
        }
        let admin_wildcard =
            grant.scope == AuthorizationScope::Installation && declares_system_admin;
        if grant.scope == *scope || admin_wildcard {
            matching_grant = true;
            permission_allowed |= role.permissions.contains(permission) || admin_wildcard;
        }
    }

    // Do not return Allow until every supplied grant has been validated. A
    // later duplicate or malformed grant must fail closed, regardless of order.
    if permission_allowed {
        AuthorizationDecision::Allow
    } else if matching_grant {
        AuthorizationDecision::Deny(DenyReason::PermissionNotGranted)
    } else {
        AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
    }
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn validate_object_id(value: &str) -> Result<(), RbacError> {
    if value.is_empty()
        || value.len() > MAX_ID
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(RbacError::InvalidObjectId);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perm() -> PermissionId {
        PermissionId::new("engineering", "tree", "read", 1).unwrap()
    }
    fn principal(id: &str) -> AuthenticatedPrincipal {
        AuthenticatedPrincipal::from_authenticated_user(id.into(), 1).unwrap()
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
    fn grant(user: &str, role: &str, scope: AuthorizationScope) -> RoleGrant {
        RoleGrant {
            grant_id: "grant-01".into(),
            user_id: user.into(),
            role_id: RoleId::new(role).unwrap(),
            scope,
            revision: 1,
            granted_by: "installer-01".into(),
            granted_at_unix: 100,
        }
    }

    #[test]
    fn authenticated_principal_requires_nonzero_auth_epoch() {
        assert_eq!(
            AuthenticatedPrincipal::from_authenticated_user("user-01".into(), 0),
            Err(RbacError::InvalidPrincipal)
        );
    }

    #[test]
    fn permission_ids_are_versioned_and_stable() {
        assert_eq!(perm().as_stable_key(), "engineering.tree.read@v1");
        assert!(PermissionId::new("Engineering", "tree", "read", 1).is_err());
        assert!(PermissionId::new("engineering", "tree", "read", 0).is_err());
    }

    #[test]
    fn role_ids_reject_unsafe_values() {
        assert!(RoleId::new("project-engineer").is_ok());
        assert!(RoleId::new("Project Engineer").is_err());
        assert!(RoleId::new("../admin").is_err());
    }

    #[test]
    fn exact_project_grant_allows_only_that_project() {
        let p = principal("user-01");
        let roles = [role("engineer", &[perm()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Allow
        );
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-b").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn project_grant_does_not_implicitly_grant_station_scope() {
        let p = principal("user-01");
        let roles = [role("engineer", &[perm()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::station("station-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn station_grant_does_not_leak_to_sibling_station() {
        let p = principal("user-01");
        let roles = [role("operator", &[perm()])];
        let grants = [grant(
            "user-01",
            "operator",
            AuthorizationScope::station("station-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::station("station-b").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn a_permission_without_matching_scope_is_denied() {
        let p = principal("user-01");
        let roles = [role("engineer", &[perm()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        let write = PermissionId::new("engineering", "tree", "write", 1).unwrap();
        assert_eq!(
            authorize(
                &p,
                &write,
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::PermissionNotGranted)
        );
    }

    #[test]
    fn another_users_grant_is_not_authority() {
        let p = principal("user-02");
        let roles = [role("engineer", &[perm()])];
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn only_explicit_installation_admin_is_a_cross_scope_wildcard() {
        let p = principal("user-01");
        let roles = [role("system-admin", &[PermissionId::system_admin()])];
        let grants = [grant(
            "user-01",
            "system-admin",
            AuthorizationScope::Installation,
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::station("station-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Allow
        );
    }

    #[test]
    fn system_admin_on_project_scope_is_rejected_even_for_same_scope_request() {
        let p = principal("user-01");
        let admin = PermissionId::system_admin();
        let roles = [role("admin", std::slice::from_ref(&admin))];
        let grants = [grant(
            "user-01",
            "admin",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &p,
                &admin,
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::InvalidRequest)
        );
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::station("station-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::InvalidRequest)
        );
    }

    #[test]
    fn malformed_requested_permission_is_denied() {
        let p = principal("user-01");
        let malformed: PermissionId = serde_json::from_str(
            r#"{"namespace":"Engineering","resource":"tree","action":"read","version":1}"#,
        )
        .unwrap();
        assert_eq!(
            authorize(
                &p,
                &malformed,
                &AuthorizationScope::project("project-a").unwrap(),
                &[],
                &[]
            ),
            AuthorizationDecision::Deny(DenyReason::InvalidRequest)
        );
    }

    #[test]
    fn installation_grant_does_not_implicitly_inherit_to_projects() {
        let p = principal("user-01");
        let roles = [role("install-reader", &[perm()])];
        let grants = [grant(
            "user-01",
            "install-reader",
            AuthorizationScope::Installation,
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::NoMatchingGrant)
        );
    }

    #[test]
    fn unknown_roles_and_duplicate_role_definitions_fail_closed() {
        let p = principal("user-01");
        let grants = [grant(
            "user-01",
            "missing",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &[],
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::UnknownRole)
        );
        let duplicate = role("engineer", &[perm()]);
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &[duplicate.clone(), duplicate],
                &[]
            ),
            AuthorizationDecision::Deny(DenyReason::DuplicateRoleDefinition)
        );
    }

    #[test]
    fn malformed_deserialized_permission_and_role_fail_closed() {
        let p = principal("user-01");
        let invalid_permission: PermissionId = serde_json::from_str(
            r#"{"namespace":"Engineering","resource":"tree","action":"read","version":1}"#,
        )
        .unwrap();
        let invalid_role_id: RoleId = serde_json::from_str(r#""../root""#).unwrap();
        let invalid_role = RoleDefinition {
            role_id: invalid_role_id,
            display_name: "Invalid".into(),
            revision: 1,
            permissions: [invalid_permission].into_iter().collect(),
        };
        let grants = [grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        )];
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &[invalid_role],
                &grants
            ),
            AuthorizationDecision::Deny(DenyReason::InvalidRequest)
        );
    }

    #[test]
    fn duplicate_grant_ids_fail_closed() {
        let p = principal("user-01");
        let roles = [role("engineer", &[perm()])];
        let one = grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        );
        let two = one.clone();
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &[one, two]
            ),
            AuthorizationDecision::Deny(DenyReason::InvalidRequest)
        );
    }

    #[test]
    fn malformed_grant_fails_closed() {
        let p = principal("user-01");
        let roles = [role("engineer", &[perm()])];
        let mut bad = grant(
            "user-01",
            "engineer",
            AuthorizationScope::project("project-a").unwrap(),
        );
        bad.revision = 0;
        assert_eq!(
            authorize(
                &p,
                &perm(),
                &AuthorizationScope::project("project-a").unwrap(),
                &roles,
                &[bad]
            ),
            AuthorizationDecision::Deny(DenyReason::InvalidRequest)
        );
    }
}
