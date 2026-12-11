//! Trusted role-delegation checks.
//!
//! A caller must prove both the authority to manage assignments and possession
//! of every permission included in the role being delegated at the exact target
//! scope. This prevents a role manager from granting privileges they do not
//! themselves hold.

use crate::{
    identity_store::{RoleAssignment, RoleAssignmentScope, ScopedPrincipal},
    rbac::{role_permissions, Scope},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleDelegationDenied {
    ActorMismatch,
    SelfAssignment,
    UnknownRole,
    MissingScope,
    MissingRoleManagement,
    PrivilegeEscalation,
}

pub fn authorize_role_assignment(
    actor: &ScopedPrincipal,
    assignment: &RoleAssignment,
) -> Result<(), RoleDelegationDenied> {
    if actor.user_id != assignment.assigned_by {
        return Err(RoleDelegationDenied::ActorMismatch);
    }
    if actor.user_id == assignment.user_id {
        return Err(RoleDelegationDenied::SelfAssignment);
    }

    let permissions = role_permissions(&assignment.role_id);
    if permissions.is_empty() {
        return Err(RoleDelegationDenied::UnknownRole);
    }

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

    let scope_is_complete = match scope {
        Scope::Installation => installation_id.is_some(),
        Scope::Project => project_id.is_some(),
        Scope::Station => project_id.is_some() && station_id.is_some(),
    };
    if !scope_is_complete {
        return Err(RoleDelegationDenied::MissingScope);
    }

    actor.require(
        "role.assign",
        scope,
        installation_id,
        project_id,
        station_id,
    ).map_err(|_| RoleDelegationDenied::MissingRoleManagement)?;

    for permission in permissions {
        actor.require(
            permission,
            scope,
            installation_id,
            project_id,
            station_id,
        ).map_err(|_| RoleDelegationDenied::PrivilegeEscalation)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity_store::{IdentityStore, RoleAssignment};
    use tempfile::tempdir;

    fn assignment(user: &str, role: &str) -> RoleAssignment {
        RoleAssignment {
            assignment_id: format!("assignment-{user}-{role}"),
            user_id: user.into(),
            role_id: role.into(),
            scope: RoleAssignmentScope::Project,
            installation_id: None,
            project_id: Some("project-1".into()),
            station_id: None,
            assigned_by: "actor-1".into(),
            assigned_at: "2026-12-11T00:00:00Z".into(),
        }
    }

    fn actor_with_roles(roles: &[&str]) -> (tempfile::TempDir, ScopedPrincipal) {
        let directory = tempdir().unwrap();
        let store = IdentityStore::open(directory.path().join("identity.json")).unwrap();
        store.create_user("actor-1", "actor.one", "Actor One",
            "StrongIndustrialPassword2026", "2026-12-11T00:00:00Z").unwrap();
        for role in roles {
            let mut item = assignment("actor-1", role);
            item.assignment_id = format!("actor-{role}");
            item.role_id = (*role).into();
            store.assign_role(item).unwrap();
        }
        let principal = store.principal_for_user("actor-1").unwrap();
        (directory, principal)
    }

    #[test]
    fn assignment_requires_role_management_and_every_delegated_permission() {
        let (_directory, actor) = actor_with_roles(&["project_administrator", "avic_security_admin"]);
        assert_eq!(authorize_role_assignment(&actor, &assignment("target-1", "engineer")), Ok(()));
    }

    #[test]
    fn role_manager_cannot_grant_permissions_the_actor_does_not_have() {
        let (_directory, actor) = actor_with_roles(&["avic_security_admin"]);
        assert_eq!(
            authorize_role_assignment(&actor, &assignment("target-1", "engineer")),
            Err(RoleDelegationDenied::PrivilegeEscalation)
        );
    }

    #[test]
    fn assignment_cannot_be_forged_for_another_actor_or_self() {
        let (_directory, actor) = actor_with_roles(&["project_administrator", "avic_security_admin"]);
        let mut forged = assignment("target-1", "engineer");
        forged.assigned_by = "someone-else".into();
        assert_eq!(authorize_role_assignment(&actor, &forged), Err(RoleDelegationDenied::ActorMismatch));

        let self_assignment = assignment("actor-1", "engineer");
        assert_eq!(authorize_role_assignment(&actor, &self_assignment), Err(RoleDelegationDenied::SelfAssignment));
    }

    #[test]
    fn project_and_installation_scope_require_their_own_identifiers() {
        let (_directory, actor) = actor_with_roles(&["project_administrator", "avic_security_admin"]);
        let mut incomplete_project = assignment("target-1", "engineer");
        incomplete_project.project_id = None;
        assert_eq!(authorize_role_assignment(&actor, &incomplete_project), Err(RoleDelegationDenied::MissingScope));

        let mut incomplete_installation = assignment("target-1", "engineer");
        incomplete_installation.scope = RoleAssignmentScope::Installation;
        incomplete_installation.project_id = None;
        incomplete_installation.installation_id = None;
        assert_eq!(authorize_role_assignment(&actor, &incomplete_installation), Err(RoleDelegationDenied::MissingScope));
    }

    #[test]
    fn unknown_roles_are_rejected() {
        let (_directory, actor) = actor_with_roles(&["project_administrator", "avic_security_admin"]);
        assert_eq!(authorize_role_assignment(&actor, &assignment("target-1", "browser_superuser")),
            Err(RoleDelegationDenied::UnknownRole));
    }
}
