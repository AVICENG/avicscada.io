//! Authenticated role-management boundary.
//!
//! Callers must pass the user ID resolved from a validated server-side session.
//! Raw IdentityStore role mutations are crate-private; external services use
//! this boundary so every grant/revocation is authorized before persistence.

use crate::{
    identity_store::{IdentityStore, IdentityStoreError, RoleAssignment, RoleAssignmentScope},
    rbac::Scope,
    role_delegation::{authorize_role_assignment, RoleDelegationDenied},
};
use std::{error::Error, fmt};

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

impl RoleManagementService {
    pub fn new(store: IdentityStore) -> Self {
        Self { store }
    }

    /// Assign a role using the actor ID obtained from a validated session.
    /// The caller must not forward an actor ID supplied by the browser.
    pub fn assign_role(
        &self,
        authenticated_actor_user_id: &str,
        assignment: RoleAssignment,
    ) -> Result<(), RoleManagementError> {
        let actor = self.store.principal_for_user(authenticated_actor_user_id)?;
        authorize_role_assignment(&actor, &assignment)?;
        self.store.assign_role(assignment)?;
        Ok(())
    }

    /// Revoke a target user's assignment after checking role-management rights
    /// at the assignment's exact scope. Revocation is a privilege reduction, so
    /// the actor need not possess the permissions being removed.
    pub fn revoke_role(
        &self,
        authenticated_actor_user_id: &str,
        target_user_id: &str,
        assignment_id: &str,
    ) -> Result<(), RoleManagementError> {
        let actor = self.store.principal_for_user(authenticated_actor_user_id)?;
        let assignment = self.store.role_assignments_for_user(target_user_id)?
            .into_iter()
            .find(|item| item.assignment_id == assignment_id)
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
            Scope::Project => installation_id.is_some() && project_id.is_some(),
            Scope::Station => installation_id.is_some()
                && project_id.is_some()
                && station_id.is_some(),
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
            installation_id: Some("installation-1".into()),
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
    fn assignment_is_authorized_before_persistence() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        service.assign_role("actor-1",
            assignment("target-engineer", "target-1", "engineer", "actor-1")).unwrap();
        assert_eq!(store.role_assignments_for_user("target-1").unwrap().len(), 1);
    }

    #[test]
    fn privilege_escalation_is_rejected_and_not_persisted() {
        let (_directory, store, service) = setup(&["avic_security_admin"]);
        assert!(matches!(
            service.assign_role("actor-1",
                assignment("target-engineer", "target-1", "engineer", "actor-1")),
            Err(RoleManagementError::Denied(RoleDelegationDenied::PrivilegeEscalation))
        ));
        assert!(store.role_assignments_for_user("target-1").unwrap().is_empty());
    }

    #[test]
    fn actor_identity_must_come_from_the_authenticated_session() {
        let (_directory, store, service) =
            setup(&["project_administrator", "avic_security_admin"]);
        assert!(matches!(
            service.assign_role("actor-1",
                assignment("target-engineer", "target-1", "engineer", "forged-actor")),
            Err(RoleManagementError::Denied(RoleDelegationDenied::ActorMismatch))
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
        service.revoke_role("actor-1", "target-1", "target-engineer").unwrap();
        assert!(store.role_assignments_for_user("target-1").unwrap().is_empty());
    }

    #[test]
    fn revoke_requires_role_management_at_the_assignment_scope() {
        let (_directory, store, service) = setup(&["viewer"]);
        store.assign_role(assignment(
            "target-engineer", "target-1", "engineer", "bootstrap",
        )).unwrap();
        assert!(matches!(
            service.revoke_role("actor-1", "target-1", "target-engineer"),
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
            service.revoke_role("actor-1", "actor-1", "target-engineer"),
            Err(RoleManagementError::Store(IdentityStoreError::AssignmentNotFound))
        ));
        assert_eq!(store.role_assignments_for_user("target-1").unwrap().len(), 1);
    }
}
