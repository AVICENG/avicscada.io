//! Atomic in-process Project Store contract.
//!
//! The mutex makes compare/validate/commit atomic among callers sharing this
//! store instance. This is NOT durable storage or cross-process locking;
//! those guarantees belong to the future filesystem/database backend.
use crate::project_model::{
    decode_project_document, encode_project_document, validate_project_write, ProjectModelError,
    ProjectWritePrecondition, SystemProject, MAX_PROJECT_DOCUMENT_BYTES,
};
use crate::BlockTypeRegistry;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionRecord {
    pub project_id: String,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    pub actor: String,
    pub document_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectStoreError {
    AlreadyExists(String),
    NotFound(String),
    InvalidActor,
    InvalidProject(ProjectModelError),
    Conflict(ProjectModelError),
    RevisionExhausted,
    LockPoisoned,
}

#[derive(Clone)]
struct StoredRevision {
    record: RevisionRecord,
    project: SystemProject,
}

#[derive(Default)]
struct StoreState {
    current: BTreeMap<String, SystemProject>,
    history: BTreeMap<String, Vec<StoredRevision>>,
}

/// Thread-safe in-process reference implementation for atomic project writes.
/// A durable backend must preserve the same compare-and-swap semantics.
#[derive(Default)]
pub struct ProjectStore {
    state: Mutex<StoreState>,
}

impl ProjectStore {
    fn lock(&self) -> Result<MutexGuard<'_, StoreState>, ProjectStoreError> {
        self.state
            .lock()
            .map_err(|_| ProjectStoreError::LockPoisoned)
    }

    pub fn create(
        &self,
        project: SystemProject,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<RevisionRecord, ProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(ProjectStoreError::InvalidActor);
        }
        let bytes = encode_project_document(&project, registry)
            .map_err(ProjectStoreError::InvalidProject)?;
        let mut state = self.lock()?;
        if state.current.contains_key(&project.id) {
            return Err(ProjectStoreError::AlreadyExists(project.id));
        }
        let record = RevisionRecord {
            project_id: project.id.clone(),
            revision: project.revision,
            parent_revision: None,
            actor: actor.to_owned(),
            document_bytes: bytes.len(),
        };
        state.current.insert(project.id.clone(), project.clone());
        state
            .history
            .entry(project.id.clone())
            .or_default()
            .push(StoredRevision {
                record: record.clone(),
                project,
            });
        Ok(record)
    }

    pub fn load(&self, project_id: &str) -> Result<SystemProject, ProjectStoreError> {
        self.lock()?
            .current
            .get(project_id)
            .cloned()
            .ok_or_else(|| ProjectStoreError::NotFound(project_id.to_owned()))
    }

    /// Validation and replacement occur under one mutex acquisition. No two
    /// writers can both commit against the same observed project revision.
    pub fn save(
        &self,
        proposed: SystemProject,
        precondition: &ProjectWritePrecondition,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<RevisionRecord, ProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(ProjectStoreError::InvalidActor);
        }
        let bytes = encode_project_document(&proposed, registry)
            .map_err(ProjectStoreError::InvalidProject)?;
        if bytes.len() > MAX_PROJECT_DOCUMENT_BYTES {
            return Err(ProjectStoreError::InvalidProject(
                ProjectModelError::DocumentTooLarge,
            ));
        }

        let mut state = self.lock()?;
        let current = state
            .current
            .get(&precondition.project_id)
            .ok_or_else(|| ProjectStoreError::NotFound(precondition.project_id.clone()))?;
        validate_project_write(current, &proposed, precondition, registry)
            .map_err(ProjectStoreError::Conflict)?;
        let parent_revision = current.revision;
        let record = RevisionRecord {
            project_id: proposed.id.clone(),
            revision: proposed.revision,
            parent_revision: Some(parent_revision),
            actor: actor.to_owned(),
            document_bytes: bytes.len(),
        };
        state.current.insert(proposed.id.clone(), proposed.clone());
        state
            .history
            .entry(proposed.id.clone())
            .or_default()
            .push(StoredRevision {
                record: record.clone(),
                project: proposed,
            });
        Ok(record)
    }

    pub fn history(&self, project_id: &str) -> Result<Vec<RevisionRecord>, ProjectStoreError> {
        let state = self.lock()?;
        let revisions = state
            .history
            .get(project_id)
            .ok_or_else(|| ProjectStoreError::NotFound(project_id.to_owned()))?;
        Ok(revisions.iter().map(|item| item.record.clone()).collect())
    }

    /// Restore a historical snapshot as a NEW revision; history is never
    /// rewritten and a stale caller cannot roll back a newer project.
    pub fn restore(
        &self,
        project_id: &str,
        target_revision: u64,
        expected_current_revision: u64,
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<RevisionRecord, ProjectStoreError> {
        if actor.trim().is_empty() {
            return Err(ProjectStoreError::InvalidActor);
        }
        let mut state = self.lock()?;
        let current = state
            .current
            .get(project_id)
            .cloned()
            .ok_or_else(|| ProjectStoreError::NotFound(project_id.to_owned()))?;
        if current.revision != expected_current_revision {
            return Err(ProjectStoreError::Conflict(
                ProjectModelError::StaleProjectRevision {
                    expected: expected_current_revision,
                    actual: current.revision,
                },
            ));
        }
        let mut restored = state
            .history
            .get(project_id)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.record.revision == target_revision)
            })
            .map(|item| item.project.clone())
            .ok_or_else(|| {
                ProjectStoreError::NotFound(format!("{project_id}@{target_revision}"))
            })?;
        let next = current
            .revision
            .checked_add(1)
            .ok_or(ProjectStoreError::RevisionExhausted)?;
        restored.revision = next;
        // Restoration is a project-wide operation: bump every application
        // revision to prevent stale editor sessions from silently overwriting it.
        for app in &mut restored.applications {
            app.revision = current
                .applications
                .iter()
                .find(|current_app| current_app.id == app.id)
                .map(|current_app| current_app.revision)
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(ProjectStoreError::RevisionExhausted)?;
        }
        let bytes = encode_project_document(&restored, registry)
            .map_err(ProjectStoreError::InvalidProject)?;
        let record = RevisionRecord {
            project_id: project_id.to_owned(),
            revision: next,
            parent_revision: Some(current.revision),
            actor: actor.to_owned(),
            document_bytes: bytes.len(),
        };
        state
            .current
            .insert(project_id.to_owned(), restored.clone());
        state
            .history
            .entry(project_id.to_owned())
            .or_default()
            .push(StoredRevision {
                record: record.clone(),
                project: restored,
            });
        Ok(record)
    }

    /// Export uses the same strict versioned codec as the canonical model.
    pub fn export(
        &self,
        project_id: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<Vec<u8>, ProjectStoreError> {
        let project = self.load(project_id)?;
        encode_project_document(&project, registry).map_err(ProjectStoreError::InvalidProject)
    }

    pub fn import(
        &self,
        bytes: &[u8],
        actor: &str,
        registry: &BlockTypeRegistry,
    ) -> Result<RevisionRecord, ProjectStoreError> {
        let project =
            decode_project_document(bytes, registry).map_err(ProjectStoreError::InvalidProject)?;
        self.create(project, actor, registry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project_model::{Application, ApplicationKind, ExecutionTarget},
        standard_logic_block_registry, FbdGraph,
    };

    fn fixture() -> (BlockTypeRegistry, SystemProject) {
        let registry = standard_logic_block_registry().unwrap();
        let project = SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 1,
            applications: vec![Application {
                id: "scada-app".into(),
                name: "SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host-a".into(),
                },
                revision: 1,
                graph: FbdGraph::default(),
                pages: vec![],
            }],
        };
        (registry, project)
    }

    #[test]
    fn save_is_revision_checked_and_history_is_append_only() {
        let (registry, project) = fixture();
        let store = ProjectStore::default();
        store
            .create(project.clone(), "engineer-a", &registry)
            .unwrap();
        let mut next = project.clone();
        next.revision = 2;
        next.applications[0].revision = 2;
        next.applications[0].name = "SCADA edited".into();
        let precondition = ProjectWritePrecondition {
            project_id: "site-a".into(),
            expected_project_revision: 1,
            application: None,
        };
        let saved = store
            .save(next.clone(), &precondition, "engineer-a", &registry)
            .unwrap();
        assert_eq!(saved.parent_revision, Some(1));
        assert_eq!(store.history("site-a").unwrap().len(), 2);
        let stale = store.save(next, &precondition, "engineer-b", &registry);
        assert!(matches!(
            stale,
            Err(ProjectStoreError::Conflict(
                ProjectModelError::StaleProjectRevision { .. }
            ))
        ));
        assert_eq!(store.load("site-a").unwrap().revision, 2);
    }

    #[test]
    fn restore_creates_new_revision_instead_of_rewriting_history() {
        let (registry, project) = fixture();
        let store = ProjectStore::default();
        store
            .create(project.clone(), "engineer-a", &registry)
            .unwrap();
        let mut next = project;
        next.revision = 2;
        next.applications[0].revision = 2;
        next.applications[0].name = "Changed".into();
        store
            .save(
                next,
                &ProjectWritePrecondition {
                    project_id: "site-a".into(),
                    expected_project_revision: 1,
                    application: None,
                },
                "engineer-a",
                &registry,
            )
            .unwrap();
        let restored = store
            .restore("site-a", 1, 2, "engineer-b", &registry)
            .unwrap();
        assert_eq!(restored.revision, 3);
        assert_eq!(store.load("site-a").unwrap().applications[0].name, "SCADA");
        assert_eq!(
            store
                .history("site-a")
                .unwrap()
                .iter()
                .map(|r| r.revision)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }
}
