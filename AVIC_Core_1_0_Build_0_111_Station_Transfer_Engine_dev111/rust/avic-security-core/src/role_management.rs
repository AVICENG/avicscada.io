//! Authenticated role-management boundary.
//!
//! Callers must pass the user ID resolved from a validated server-side session.
//! Raw IdentityStore role mutations are crate-private; external services use
//! this boundary so every grant/revocation is authorized before persistence.

use crate::{
    identity_store::{IdentityStore, IdentityStoreError, RoleAssignment, RoleAssignmentScope, UserSummary},
    rbac::{role_permissions, Scope},
    role_delegation::{authorize_role_assignment, RoleDelegationDenied},
};
use rand_core::{OsRng, RngCore};
use serde::Serialize;
use std::{error::Error, fmt, time::{SystemTime, UNIX_EPOCH}};

#[derive(Debug)]
pub enum RoleManagementError {
    Store(IdentityStoreError),
    Denied(RoleDelegationDenied),
}

impl fmt::Display for RoleManagementError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(formatter, "{error}"),
            Self::Denied(reason) => write!(formatter, "role management denied: {reason:?}"),
        }
    }
}

impl Error for RoleManagementError {}

impl From<IdentityStoreError> for RoleManagementError {
    fn from(error: IdentityStoreError) -> Self {
        Self::Store(error)
    }
}

impl From<RoleDelegationDenied> for RoleManagementError {
    fn from(reason: RoleDelegationDenied) -> Self {
        Self::Denied(reason)
    }
}

#[derive(Clone, Debug)]
pub struct RoleManagementService {
    store: IdentityStore,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProjectUserSummary {
    pub user: UserSummary,
    pub roles: Vec<RoleAssignment>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProjectPermissionGrantSummary {
    pub assignment_id: String,
    pub user_id: String,
    pub role_id: String,
    pub scope: RoleAssignmentScope,
    pub station_id: Option<String>,
    /// Permissions contributed by this role template. This is not a flattened
    /// effective-permission result; assignment scope remains explicit.
    pub permission_ids: Vec<String>,
}

impl RoleManagementService {
    pub fn new(store: IdentityStore) -> Self {
        Self { store }
    }

    /// List only users who have a role assignment in the requested Project.
    /// The caller must have user.manage at that exact Project scope.
    pub fn list_project_users(
        &self,
        authenticated_actor_user_id: &str,
        project_id: &str,
    ) -> Result<Vec<ProjectUserSummary>, RoleManagementError> {
        let actor = self.store.principal_for_user(authenticated_actor_user_id)?;
        actor.require("user.manage", Scope::Project, None, Some(project_id), None)
            .map_err(|_| RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))?;

        let users = self.store.list_users()?;
        let mut result = Vec::new();
        for user in users {
            let roles: Vec<_> = self.store.role_assignments_for_user(&user.user_id)?
                .into_iter()
                .filter(|assignment| assignment.project_id.as_deref() == Some(project_id))
                .collect();
            if !roles.is_empty() {
                result.push(ProjectUserSummary { user, roles });
            }
        }
        Ok(result)
    }

    /// List role-template permissions for assignments explicitly attached
    /// to the selected Project. Installation-level inheritance is deliberately
    /// not flattened because this service has no canonical Project-to-Installation
    /// resolver; every returned assignment preserves its source scope.
    /// Requires security.configure at the selected Project scope.
    pub fn list_project_permissions(
        &self,
        authenticated_actor_user_id: &str,
        project_id: &str,
    ) -> Result<Vec<ProjectPermissionGrantSummary>, RoleManagementError> {
        let actor = self.store.principal_for_user(authenticated_actor_user_id)?;
        actor.require("security.configure", Scope::Project, None, Some(project_id), None)
            .map_err(|_| RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))?;

        let mut result = Vec::new();
        for user in self.store.list_users()? {
            for assignment in self.store.role_assignments_for_user(&user.user_id)? {
                if assignment.project_id.as_deref() != Some(project_id) {
                    continue;
                }
                let permission_ids = role_permissions(&assignment.role_id)
                    .iter()
                    .map(|permission| (*permission).to_owned())
                    .collect();
                result.push(ProjectPermissionGrantSummary {
                    assignment_id: assignment.assignment_id,
                    user_id: assignment.user_id,
                    role_id: assignment.role_id,
                    scope: assignment.scope,
                    station_id: assignment.station_id,
                    permission_ids,
                });
            }
        }
        result.sort_by(|left, right| {
            (&left.user_id, &left.role_id, &left.station_id, &left.assignment_id)
                .cmp(&(&right.user_id, &right.role_id, &right.station_id, &right.assignment_id))
        });
        Ok(result)
    }

    /// Enable or disable a project member. Disabling an account revokes all
    /// active sessions in IdentityStore. Self-disable is rejected to avoid
    /// accidental administrator lockout.
    pub fn set_project_user_enabled(
        &self,
        authenticated_actor_user_id: &str,
        target_user_id: &str,
        project_id: &str,
        enabled: bool,
    ) -> Result<UserSummary, RoleManagementError> {
        if !enabled && authenticated_actor_user_id == target_user_id {
            return Err(RoleManagementError::Denied(RoleDelegationDenied::SelfAssignment));
        }
        let actor = self.store.principal_for_user(authenticated_actor_user_id)?;
        actor.require("user.manage", Scope::Project, None, Some(project_id), None)
            .map_err(|_| RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))?;

        let assignments = self.store.role_assignments_for_user(target_user_id)?;
        let is_project_member = assignments
            .iter()
            .any(|assignment| assignment.project_id.as_deref() == Some(project_id));
        if !is_project_member {
            return Err(RoleManagementError::Store(IdentityStoreError::UserNotFound));
        }
        // IdentityStore account enablement is global and revokes every session.
        // A Project administrator must not disable an identity that has grants
        // in another Project or at Installation scope.
        if assignments
            .iter()
            .any(|assignment| assignment.project_id.as_deref() != Some(project_id))
        {
            return Err(RoleManagementError::Denied(
                RoleDelegationDenied::MissingRoleManagement,
            ));
        }

        let timestamp = format!("unix:{}", SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs());
        Ok(self.store.set_user_enabled(target_user_id, enabled, &timestamp)?)
    }

    /// Create a project-scoped role assignment. The service generates the
    /// assignment ID, actor attribution and timestamp; none come from the client.
    pub fn assign_project_role(
        &self,
        authenticated_actor_user_id: &str,
        target_user_id: &str,
        role_id: &str,
        project_id: &str,
    ) -> Result<RoleAssignment, RoleManagementError> {
        self.assign_generated_role(
            authenticated_actor_user_id,
            target_user_id,
            role_id,
            RoleAssignmentScope::Project,
            Some(project_id),
            None,
        )
    }

    /// Create a station-scoped role assignment bound to its parent Project.
    pub fn assign_station_role(
        &self,
        authenticated_actor_user_id: &str,
        target_user_id: &str,
        role_id: &str,
        project_id: &str,
        station_id: &str,
    ) -> Result<RoleAssignment, RoleManagementError> {
        self.assign_generated_role(
            authenticated_actor_user_id,
            target_user_id,
            role_id,
            RoleAssignmentScope::Station,
            Some(project_id),
            Some(station_id),
        )
    }

    fn assign_generated_role(
        &self,
        authenticated_actor_user_id: &str,
        target_user_id: &str,
        role_id: &str,
        scope: RoleAssignmentScope,
        project_id: Option<&str>,
        station_id: Option<&str>,
    ) -> Result<RoleAssignment, RoleManagementError> {
        let assignment = RoleAssignment {
            assignment_id: new_assignment_id(),
            user_id: target_user_id.to_owned(),
            role_id: role_id.to_owned(),
            scope,
            installation_id: None,
            project_id: project_id.map(str::to_owned),
            station_id: station_id.map(str::to_owned),
            assigned_by: authenticated_actor_user_id.to_owned(),
            assigned_at: format!("unix:{}", SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()),
        };
        self.assign_role(authenticated_actor_user_id, assignment.clone())?;
        Ok(assignment)
    }

    /// Internal authorization path. The actor ID is resolved from the
    /// validated server-side session by the API host.
    pub(crate) fn assign_role(
        &self,
        authenticated_actor_user_id: &str,
        assignment: RoleAssignment,
    ) -> Result<(), RoleManagementError> {
        let actor = self.store.principal_for_user(authenticated_actor_user_id)?;
        authorize_role_assignment(&actor, &assignment)?;
        self.store.assign_role(assignment)?;
        Ok(())
    }

    /// Revoke a target user's assignment only within the Project selected by
    /// the route. Revocation reduces privileges and needs role.assign at that
    /// exact scope, but not the permissions being removed.
    pub fn revoke_role_in_project(
        &self,
        authenticated_actor_user_id: &str,
        target_user_id: &str,
        project_id: &str,
        assignment_id: &str,
    ) -> Result<(), RoleManagementError> {
        let actor = self.store.principal_for_user(authenticated_actor_user_id)?;
        let assignment = self.store.role_assignments_for_user(target_user_id)?
            .into_iter()
            .find(|item| item.assignment_id == assignment_id
                && item.project_id.as_deref() == Some(project_id))
            .ok_or(RoleManagementError::Store(IdentityStoreError::AssignmentNotFound))?;

        let (scope, installation_id, project_id, station_id) = match assignment.scope {
            RoleAssignmentScope::Installation => (
                Scope::Installation,
                assignment.installation_id.as_deref(),
                None,
                None,
            ),
            RoleAssignmentScope::Project => (
                Scope::Project,
                assignment.installation_id.as_deref(),
                assignment.project_id.as_deref(),
                None,
            ),
            RoleAssignmentScope::Station => (
                Scope::Station,
                assignment.installation_id.as_deref(),
                assignment.project_id.as_deref(),
                assignment.station_id.as_deref(),
            ),
        };

        let complete_scope = match scope {
            Scope::Installation => installation_id.is_some(),
            Scope::Project => project_id.is_some(),
            Scope::Station => project_id.is_some() && station_id.is_some(),
        };
        if !complete_scope {
            return Err(RoleManagementError::Denied(RoleDelegationDenied::MissingScope));
        }

        actor.require("role.assign", scope, installation_id, project_id, station_id)
            .map_err(|_| RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))?;

        self.store.revoke_role_if_matches(&assignment)?;
        Ok(())
    }
}

fn new_assignment_id() -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    let mut value = String::with_capacity(37);
    value.push_str("role-");
    for byte in bytes {
        value.push(HEX[(byte >> 4) as usize] as char);
        value.push(HEX[(byte & 0x0f) as usize] as char);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn assignment(
        assignment_id: &str,
        user_id: &str,
        role_id: &str,
        assigned_by: &str,
    ) -> RoleAssignment {
        RoleAssignment {
            assignment_id: assignment_id.into(),
            user_id: user_id.into(),
            role_id: role_id.into(),
            scope: RoleAssignmentScope::Project,
            installation_id: None,
            project_id: Some("project-1".into()),
            station_id: None,
            assigned_by: assigned_by.into(),
            assigned_at: "2026-12-11T00:00:00Z".into(),
        }
    }

    fn setup(actor_roles: &[&str]) -> (tempfile::TempDir, IdentityStore, RoleManagementService) {
        let directory = tempdir().unwrap();
        let store = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        store.create_user("actor-1", "actor.one", "Actor One",
            "IndustrialPassword2026!", "2026-12-11T00:00:00Z").unwrap();
        store.create_user("target-1", "target.one", "Target One",
            "IndustrialPassword2026!", "2026-12-11T00:00:00Z").unwrap();
        for role in actor_roles {
            store.assign_role(assignment(
                &format!("actor-{role}"), "actor-1", role, "bootstrap",
            )).unwrap();
        }
        let service = RoleManagementService::new(store.clone());
        (directory, store, service)
    }


    #[test]
    fn project_user_manager_lists_only_members_of_the_selected_project() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();

        store.create_user(
            "other-project-user",
            "other.project",
            "Other Project User",
            "IndustrialPassword2026!",
            "2026-12-11T00:00:00Z",
        ).unwrap();
        let mut other_project_assignment = assignment(
            "other-project-engineer",
            "other-project-user",
            "engineer",
            "bootstrap",
        );
        other_project_assignment.project_id = Some("project-2".into());
        store.assign_role(other_project_assignment).unwrap();

        let users = service.list_project_users("actor-1", "project-1").unwrap();
        assert_eq!(users.len(), 2);
        let actor = users.iter().find(|entry| entry.user.user_id == "actor-1").unwrap();
        let target = users.iter().find(|entry| entry.user.user_id == "target-1").unwrap();
        assert!(users.iter().all(|entry| entry.user.user_id != "other-project-user"));
        assert_eq!(actor.roles.len(), 2);
        assert_eq!(target.roles.len(), 1);
        assert_eq!(target.roles[0].role_id, "engineer");
    }

    #[test]
    fn permissions_browser_lists_project_and_station_role_templates_without_flattening_scope() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        let mut station = assignment(
            "target-station-operator", "target-1", "operator", "bootstrap",
        );
        station.scope = RoleAssignmentScope::Station;
        station.station_id = Some("station-7".into());
        store.assign_role(station).unwrap();

        let mut other_project = assignment(
            "other-project-engineer", "target-1", "engineer", "bootstrap",
        );
        other_project.project_id = Some("project-2".into());
        store.assign_role(other_project).unwrap();

        let grants = service.list_project_permissions("actor-1", "project-1").unwrap();
        // The browser lists every project assignment, including the viewing administrator's own roles.
        assert_eq!(grants.len(), 4);
        assert!(grants.iter().any(|grant| grant.user_id == "actor-1" && grant.role_id == "project_administrator"));
        assert!(grants.iter().any(|grant| grant.user_id == "actor-1" && grant.role_id == "avic_security_admin"));
        let engineer = grants.iter()
            .find(|grant| grant.assignment_id == "target-engineer").unwrap();
        assert_eq!(engineer.scope, RoleAssignmentScope::Project);
        assert!(engineer.permission_ids.iter().any(|id| id == "logic.edit"));
        let station_operator = grants.iter()
            .find(|grant| grant.assignment_id == "target-station-operator").unwrap();
        assert_eq!(station_operator.scope, RoleAssignmentScope::Station);
        assert_eq!(station_operator.station_id.as_deref(), Some("station-7"));
        assert!(station_operator.permission_ids.iter().any(|id| id == "point.read"));
        assert!(grants.iter().all(|grant| grant.assignment_id != "other-project-engineer"));
    }

    #[test]
    fn permissions_browser_requires_security_configuration_permission() {
        let (_directory, _store, service) = setup(&["viewer"]);
        assert!(matches!(
            service.list_project_permissions("actor-1", "project-1"),
            Err(RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))
        ));
    }

    #[test]
    fn project_user_manager_denies_users_without_user_manage() {
        let (_directory, _store, service) = setup(&["viewer"]);
        assert!(matches!(
            service.list_project_users("actor-1", "project-1"),
            Err(RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))
        ));
    }

    #[test]
    fn project_admin_cannot_globally_disable_user_assigned_to_another_project() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        let mut other_project = assignment(
            "other-project-engineer", "target-1", "engineer", "bootstrap",
        );
        other_project.project_id = Some("project-2".to_owned());
        store.assign_role(other_project).unwrap();

        assert!(matches!(
            service.set_project_user_enabled("actor-1", "target-1", "project-1", false),
            Err(RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))
        ));
        assert!(store.list_users().unwrap().iter()
            .find(|user| user.user_id == "target-1").unwrap().enabled);
    }

    #[test]
    fn disabling_project_user_revokes_sessions_and_blocks_self_disable() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        let session = store.create_session("target-1", 1_000, 300, 3_600).unwrap();
        let updated = service.set_project_user_enabled(
            "actor-1", "target-1", "project-1", false,
        ).unwrap();
        assert!(!updated.enabled);
        assert_eq!(store.validate_session(&session.token, 1_001, 300).unwrap(), None);
        assert!(matches!(
            service.set_project_user_enabled("actor-1", "actor-1", "project-1", false),
            Err(RoleManagementError::Denied(RoleDelegationDenied::SelfAssignment))
        ));
    }

    #[test]
    fn assignment_is_authorized_before_persistence() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        let created = service.assign_project_role("actor-1", "target-1", "engineer", "project-1").unwrap();
        assert_eq!(created.assigned_by, "actor-1");
        assert!(created.assignment_id.starts_with("role-"));
        assert_eq!(store.role_assignments_for_user("target-1").unwrap().len(), 1);
    }

    #[test]
    fn privilege_escalation_is_rejected_and_not_persisted() {
        let (_directory, store, service) = setup(&["avic_security_admin"]);
        assert!(matches!(
            service.assign_project_role("actor-1", "target-1", "engineer", "project-1"),
            Err(RoleManagementError::Denied(RoleDelegationDenied::PrivilegeEscalation))
        ));
        assert!(store.role_assignments_for_user("target-1").unwrap().is_empty());
    }

    #[test]
    fn authorized_revoke_removes_only_the_selected_assignment() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        service.revoke_role_in_project("actor-1", "target-1", "project-1", "target-engineer").unwrap();
        assert!(store.role_assignments_for_user("target-1").unwrap().is_empty());
    }


    #[test]
    fn station_assignment_is_bound_to_project_and_station() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        let created = service.assign_station_role(
            "actor-1", "target-1", "engineer", "project-1", "station-7",
        ).unwrap();
        assert_eq!(created.scope, RoleAssignmentScope::Station);
        assert_eq!(created.installation_id, None);
        assert_eq!(created.project_id.as_deref(), Some("project-1"));
        assert_eq!(created.station_id.as_deref(), Some("station-7"));
        assert_eq!(store.role_assignments_for_user("target-1").unwrap().len(), 1);
    }

    #[test]
    fn project_route_cannot_revoke_assignment_from_another_project() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        assert!(matches!(
            service.revoke_role_in_project("actor-1", "target-1", "project-2", "target-engineer"),
            Err(RoleManagementError::Store(IdentityStoreError::AssignmentNotFound))
        ));
        assert_eq!(store.role_assignments_for_user("target-1").unwrap().len(), 1);
    }

    #[test]
    fn revoke_requires_role_management_at_the_assignment_scope() {
        let (_directory, store, service) = setup(&["viewer"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        assert!(matches!(
            service.revoke_role_in_project("actor-1", "target-1", "project-1", "target-engineer"),
            Err(RoleManagementError::Denied(RoleDelegationDenied::MissingRoleManagement))
        ));
        assert_eq!(store.role_assignments_for_user("target-1").unwrap().len(), 1);
    }

    #[test]
    fn assignment_id_cannot_be_used_to_revoke_another_users_role() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        assert!(matches!(
            service.revoke_role_in_project("actor-1", "actor-1", "project-1", "target-engineer"),
            Err(RoleManagementError::Store(IdentityStoreError::AssignmentNotFound))
        ));
        assert_eq!(store.role_assignments_for_user("target-1").unwrap().len(), 1);
    }
}
