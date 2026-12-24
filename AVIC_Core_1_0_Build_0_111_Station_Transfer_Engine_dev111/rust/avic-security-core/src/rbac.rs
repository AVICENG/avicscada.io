//! Role and resource-scope authorization primitives for the AVIC platform.

use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Installation,
    Project,
    Station,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub permission_id: String,
    pub scope: Scope,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub permission_id: String,
    pub installation_id: Option<String>,
    pub project_id: Option<String>,
    pub station_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    pub user_id: String,
    pub permissions: BTreeSet<String>,
    pub installation_ids: BTreeSet<String>,
    pub project_ids: BTreeSet<String>,
    /// Exact Project + Station grants. A station identifier alone is never a
    /// cross-project authorization token.
    pub station_grants: BTreeSet<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrincipalBuildError {
    InvalidUserId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessDeniedReason {
    MissingPermission,
    InstallationScopeDenied,
    ProjectScopeDenied,
    StationScopeDenied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessDenied {
    pub reason: AccessDeniedReason,
}

impl Principal {
    /// Reconstruct the effective principal from trusted persisted roles/grants.
    /// Unknown roles add no permissions; client-provided role names are never
    /// accepted as an authorization source.
    pub fn from_roles_and_grants(
        user_id: impl Into<String>,
        role_ids: impl IntoIterator<Item = String>,
        grants: impl IntoIterator<Item = Grant>,
    ) -> Result<Self, PrincipalBuildError> {
        let user_id = user_id.into();
        if user_id.trim().is_empty() {
            return Err(PrincipalBuildError::InvalidUserId);
        }

        let roles: BTreeSet<String> = role_ids.into_iter().collect();
        let mut principal = Self {
            user_id,
            permissions: BTreeSet::new(),
            installation_ids: BTreeSet::new(),
            project_ids: BTreeSet::new(),
            station_grants: BTreeSet::new(),
        };

        for role in &roles {
            principal.permissions.extend(
                role_permissions(role)
                    .iter()
                    .map(|permission| (*permission).to_owned()),
            );
        }

        for grant in grants {
            if grant.permission_id.trim().is_empty()
                || grant
                    .permission_id
                    .bytes()
                    .any(|byte| byte.is_ascii_whitespace())
            {
                continue;
            }
            principal.permissions.insert(grant.permission_id);
            match (grant.installation_id, grant.project_id, grant.station_id) {
                (_, Some(project_id), Some(station_id))
                    if !project_id.trim().is_empty() && !station_id.trim().is_empty() =>
                {
                    // A station grant is not promoted to Project or Installation scope.
                    principal.station_grants.insert((project_id, station_id));
                }
                (_, Some(project_id), None) if !project_id.trim().is_empty() => {
                    principal.project_ids.insert(project_id);
                }
                (Some(installation_id), None, None) if !installation_id.trim().is_empty() => {
                    principal.installation_ids.insert(installation_id);
                }
                _ => {}
            }
        }

        if roles.contains("system_administrator") {
            principal.installation_ids.insert("*".to_owned());
            principal.project_ids.insert("*".to_owned());
            principal
                .station_grants
                .insert(("*".to_owned(), "*".to_owned()));
        }

        Ok(principal)
    }
}

/// Exact role permission templates defined by the AVIC role catalog.
/// Keep this catalog versioned and covered by authorization tests.
pub fn role_permissions(role_id: &str) -> &'static [&'static str] {
    match role_id {
        "customer_administrator" => &[
            "project.read",
            "station.read",
            "point.read",
            "point.write",
            "alarm.read",
            "alarm.acknowledge",
            "trend.read",
            "report.read",
            "report.export",
            "schedule.configure",
            "user.manage",
            "backup.create",
        ],
        "system_administrator" => &["*"],
        "project_administrator" => &[
            "project.read",
            "project.configure",
            "station.read",
            "station.start",
            "station.stop",
            "point.read",
            "point.create",
            "point.delete",
            "point.write",
            "logic.read",
            "logic.edit",
            "logic.deploy",
            "driver.install",
            "driver.configure",
            "history.configure",
            "alarm.read",
            "alarm.acknowledge",
            "audit.read",
        ],
        "engineer" => &[
            "project.read",
            "station.read",
            "station.start",
            "station.stop",
            "point.read",
            "point.create",
            "point.write",
            "logic.read",
            "logic.edit",
            "logic.deploy",
            "driver.configure",
            "history.configure",
            "alarm.read",
            "alarm.acknowledge",
        ],
        "bacnet_maintenance" => &[
            "project.read",
            "station.read",
            "bacnet.time_sync",
            "bacnet.change_device_id",
            "bacnet.cov.manage",
        ],
        "operator" => &[
            "project.read",
            "station.read",
            "point.read",
            "point.write",
            "alarm.read",
            "alarm.acknowledge",
        ],
        "dispatcher" => &[
            "project.read",
            "station.read",
            "point.read",
            "alarm.read",
            "alarm.acknowledge",
        ],
        "viewer" => &["project.read", "station.read", "point.read", "alarm.read"],
        "avic_viewer" => &[
            "project.read",
            "station.read",
            "point.read",
            "graphics.read",
            "alarm.read",
            "trend.read",
            "event.read",
        ],
        "avic_operator" => &[
            "project.read",
            "station.read",
            "point.read",
            "graphics.read",
            "alarm.read",
            "alarm.acknowledge",
            "event.read",
            "trend.read",
            "equipment.command.start",
            "equipment.command.stop",
        ],
        "avic_senior_operator" => &[
            "project.read",
            "station.read",
            "point.read",
            "graphics.read",
            "alarm.read",
            "alarm.acknowledge",
            "event.read",
            "trend.read",
            "equipment.command.start",
            "equipment.command.stop",
            "setpoint.write",
            "schedule.configure",
            "equipment.manual_mode",
        ],
        "avic_engineer" => &[
            "project.read",
            "project.configure",
            "station.read",
            "station.start",
            "station.stop",
            "point.read",
            "point.create",
            "point.write",
            "graphics.read",
            "graphics.configure",
            "graphics.binding.configure",
            "graphics.publish",
            "alarm.read",
            "alarm.acknowledge",
            "event.read",
            "trend.read",
            "schedule.configure",
            "logic.read",
            "logic.edit",
            "logic.deploy",
            "driver.configure",
            "history.configure",
            "network.discovery",
        ],
        "avic_security_admin" => &[
            "project.read",
            "station.read",
            "point.read",
            "graphics.read",
            "alarm.read",
            "event.read",
            "audit.read",
            "user.manage",
            "role.assign",
            "security.configure",
            "bacnet.priority.delegate",
            "bacnet.lease.manage",
        ],
        _ => &[],
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AuthorizationService;

impl AuthorizationService {
    pub fn require(
        &self,
        principal: &Principal,
        permission_id: &str,
        scope: Scope,
        installation_id: Option<&str>,
        project_id: Option<&str>,
        station_id: Option<&str>,
    ) -> Result<(), AccessDenied> {
        if !principal.permissions.contains(permission_id) && !principal.permissions.contains("*") {
            return Err(AccessDenied {
                reason: AccessDeniedReason::MissingPermission,
            });
        }

        let allowed = match scope {
            Scope::Installation => installation_id.is_some_and(|id| {
                principal.installation_ids.contains(id) || principal.installation_ids.contains("*")
            }),
            Scope::Project => project_id.is_some_and(|id| {
                principal.project_ids.contains(id) || principal.project_ids.contains("*")
            }),
            Scope::Station => project_id
                .zip(station_id)
                .is_some_and(|(project, station)| {
                    principal
                        .station_grants
                        .contains(&(project.to_owned(), station.to_owned()))
                        || principal
                            .station_grants
                            .contains(&("*".to_owned(), "*".to_owned()))
                }),
        };
        if allowed {
            return Ok(());
        }

        let reason = match scope {
            Scope::Installation => AccessDeniedReason::InstallationScopeDenied,
            Scope::Project => AccessDeniedReason::ProjectScopeDenied,
            Scope::Station => AccessDeniedReason::StationScopeDenied,
        };
        Err(AccessDenied { reason })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(permission: &str, station: &str) -> Grant {
        Grant {
            permission_id: permission.to_owned(),
            installation_id: None,
            project_id: Some("project-A".to_owned()),
            station_id: Some(station.to_owned()),
        }
    }

    #[test]
    fn station_grants_are_exactly_scoped() {
        let principal = Principal::from_roles_and_grants(
            "operator-1",
            Vec::<String>::new(),
            [grant("station.read", "station-A")],
        )
        .unwrap();
        let authorization = AuthorizationService;
        assert!(authorization
            .require(
                &principal,
                "station.read",
                Scope::Station,
                None,
                Some("project-A"),
                Some("station-A")
            )
            .is_ok());
        assert_eq!(
            authorization.require(
                &principal,
                "station.read",
                Scope::Station,
                None,
                Some("project-A"),
                Some("station-B")
            ),
            Err(AccessDenied {
                reason: AccessDeniedReason::StationScopeDenied
            })
        );
    }

    #[test]
    fn system_administrator_has_explicit_global_scope_and_permission() {
        let principal = Principal::from_roles_and_grants(
            "root",
            ["system_administrator".to_owned()],
            Vec::<Grant>::new(),
        )
        .unwrap();
        assert!(AuthorizationService
            .require(
                &principal,
                "license.manage",
                Scope::Installation,
                Some("install-1"),
                None,
                None
            )
            .is_ok());
    }

    #[test]
    fn bacnet_maintenance_role_has_only_explicit_device_manager_capabilities() {
        let maintenance = Principal::from_roles_and_grants(
            "bacnet-tech",
            ["bacnet_maintenance".to_owned()],
            Vec::<Grant>::new(),
        )
        .unwrap();
        assert!(maintenance.permissions.contains("bacnet.time_sync"));
        assert!(maintenance.permissions.contains("bacnet.change_device_id"));
        assert!(maintenance.permissions.contains("bacnet.cov.manage"));
        assert!(maintenance.permissions.contains("station.read"));
        assert!(!maintenance.permissions.contains("point.write"));
        assert!(!maintenance.permissions.contains("driver.configure"));

        let engineer = Principal::from_roles_and_grants(
            "engineer-without-bacnet-maintenance",
            ["engineer".to_owned()],
            Vec::<Grant>::new(),
        )
        .unwrap();
        assert!(!engineer.permissions.contains("bacnet.time_sync"));
        assert!(!engineer.permissions.contains("bacnet.change_device_id"));
        assert!(!engineer.permissions.contains("bacnet.cov.manage"));
    }

    #[test]
    fn engineer_role_does_not_gain_user_management_or_global_scope() {
        let principal = Principal::from_roles_and_grants(
            "engineer-1",
            ["engineer".to_owned()],
            [Grant {
                permission_id: "station.read".to_owned(),
                installation_id: None,
                project_id: Some("project-A".to_owned()),
                station_id: Some("station-A".to_owned()),
            }],
        )
        .unwrap();
        assert!(principal.permissions.contains("logic.deploy"));
        assert!(principal.permissions.contains("history.configure"));
        assert!(!principal.permissions.contains("user.manage"));
        assert!(!principal.project_ids.contains("*"));
        assert_eq!(
            AuthorizationService.require(
                &principal,
                "user.manage",
                Scope::Project,
                None,
                Some("project-A"),
                None
            ),
            Err(AccessDenied {
                reason: AccessDeniedReason::MissingPermission
            })
        );
    }

    #[test]
    fn customer_administrator_is_not_an_engineering_administrator() {
        let principal = Principal::from_roles_and_grants(
            "customer-admin",
            ["customer_administrator".to_owned()],
            [Grant {
                permission_id: "point.read".to_owned(),
                installation_id: None,
                project_id: Some("project-A".to_owned()),
                station_id: None,
            }],
        )
        .unwrap();
        assert!(principal.permissions.contains("user.manage"));
        assert!(!principal.permissions.contains("logic.edit"));
        assert!(!principal.permissions.contains("driver.configure"));
    }

    #[test]
    fn unknown_roles_and_invalid_grants_fail_closed() {
        let principal = Principal::from_roles_and_grants(
            "viewer-1",
            ["unknown-role".to_owned()],
            [
                grant("  ", "station-A"),
                grant("invalid permission", "station-A"),
            ],
        )
        .unwrap();
        assert!(principal.permissions.is_empty());
        assert!(principal.station_grants.is_empty());
    }

    #[test]
    fn station_grant_is_bound_to_its_project() {
        let principal = Principal::from_roles_and_grants(
            "station-operator",
            Vec::<String>::new(),
            [grant("station.read", "station-A")],
        )
        .unwrap();
        assert!(!principal.project_ids.contains("project-A"));
        assert!(AuthorizationService
            .require(
                &principal,
                "station.read",
                Scope::Station,
                None,
                Some("project-A"),
                Some("station-A"),
            )
            .is_ok());
        assert_eq!(
            AuthorizationService.require(
                &principal,
                "station.read",
                Scope::Station,
                None,
                Some("project-B"),
                Some("station-A"),
            ),
            Err(AccessDenied {
                reason: AccessDeniedReason::StationScopeDenied
            })
        );
    }

    #[test]
    fn station_grant_is_not_promoted_to_project_or_installation_scope() {
        let principal = Principal::from_roles_and_grants(
            "station-operator",
            Vec::<String>::new(),
            [Grant {
                permission_id: "point.read".to_owned(),
                installation_id: Some("install-A".to_owned()),
                project_id: Some("project-A".to_owned()),
                station_id: Some("station-A".to_owned()),
            }],
        )
        .unwrap();
        assert!(principal
            .station_grants
            .contains(&("project-A".to_owned(), "station-A".to_owned())));
        assert!(principal.project_ids.is_empty());
        assert!(principal.installation_ids.is_empty());
    }

    #[test]
    fn principal_requires_non_empty_user_identity() {
        assert_eq!(
            Principal::from_roles_and_grants("", Vec::<String>::new(), Vec::<Grant>::new()),
            Err(PrincipalBuildError::InvalidUserId)
        );
    }

    #[test]
    fn project_grants_do_not_expand_to_neighbor_projects() {
        let principal = Principal::from_roles_and_grants(
            "project-viewer",
            Vec::<String>::new(),
            [Grant {
                permission_id: "project.read".to_owned(),
                installation_id: None,
                project_id: Some("project-A".to_owned()),
                station_id: None,
            }],
        )
        .unwrap();
        assert!(AuthorizationService
            .require(
                &principal,
                "project.read",
                Scope::Project,
                None,
                Some("project-A"),
                None
            )
            .is_ok());
        assert_eq!(
            AuthorizationService.require(
                &principal,
                "project.read",
                Scope::Project,
                None,
                Some("project-B"),
                None
            ),
            Err(AccessDenied {
                reason: AccessDeniedReason::ProjectScopeDenied
            })
        );
    }

    #[test]
    fn installation_grants_do_not_expand_to_other_installations() {
        let principal = Principal::from_roles_and_grants(
            "license-admin",
            Vec::<String>::new(),
            [Grant {
                permission_id: "license.manage".to_owned(),
                installation_id: Some("install-A".to_owned()),
                project_id: None,
                station_id: None,
            }],
        )
        .unwrap();
        assert!(AuthorizationService
            .require(
                &principal,
                "license.manage",
                Scope::Installation,
                Some("install-A"),
                None,
                None
            )
            .is_ok());
        assert_eq!(
            AuthorizationService.require(
                &principal,
                "license.manage",
                Scope::Installation,
                Some("install-B"),
                None,
                None
            ),
            Err(AccessDenied {
                reason: AccessDeniedReason::InstallationScopeDenied
            })
        );
    }

    #[test]
    fn point_write_roles_do_not_grant_bacnet_priority_or_lease_authority() {
        let engineer = Principal::from_roles_and_grants(
            "engineer-1",
            ["engineer".to_owned()],
            Vec::<Grant>::new(),
        )
        .unwrap();
        let operator = Principal::from_roles_and_grants(
            "operator-1",
            ["operator".to_owned()],
            Vec::<Grant>::new(),
        )
        .unwrap();
        let security_admin = Principal::from_roles_and_grants(
            "security-admin-1",
            ["avic_security_admin".to_owned()],
            ["bacnet.priority.delegate", "bacnet.lease.manage"]
                .into_iter()
                .map(|permission_id| Grant {
                    permission_id: permission_id.to_owned(),
                    installation_id: Some("installation-1".to_owned()),
                    project_id: Some("project-A".to_owned()),
                    station_id: Some("station-A".to_owned()),
                }),
        )
        .unwrap();
        let authorization = AuthorizationService;

        for principal in [&engineer, &operator] {
            assert!(principal.permissions.contains("point.write"));
            for permission in ["bacnet.priority.delegate", "bacnet.lease.manage"] {
                assert_eq!(
                    authorization.require(
                        principal,
                        permission,
                        Scope::Station,
                        None,
                        Some("project-A"),
                        Some("station-A"),
                    ),
                    Err(AccessDenied {
                        reason: AccessDeniedReason::MissingPermission
                    })
                );
            }
        }

        for permission in ["bacnet.priority.delegate", "bacnet.lease.manage"] {
            assert!(authorization
                .require(
                    &security_admin,
                    permission,
                    Scope::Station,
                    None,
                    Some("project-A"),
                    Some("station-A"),
                )
                .is_ok());
        }
    }
}
