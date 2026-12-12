//! Store-backed read service for the canonical Engineering Tree.
//!
//! The service obtains Project, Station and binding resources through one
//! committed TransactionalEngineeringStore manifest, then delegates projection
//! to the pure tree API. Legacy DurableProjectStore access exists only in tests.
//! It is transport-neutral: HTTP callers must enforce user authentication,
//! RBAC and request policy before invoking this read-only service.

#[cfg(test)]
use crate::durable_project_store::DurableProjectStore;
use crate::durable_project_store::{DurableProjectStoreError, ProjectStationSnapshot};
use crate::transactional_engineering_store::{
    EngineeringSnapshotStoreError, TransactionalEngineeringStore,
};
use crate::tree_api::{
    breadcrumbs_with_station_resources, children_with_station_resources,
    search_with_station_resources, TreeError, TreeNode, TreePage, TreeQuery, MAX_PAGE_SIZE,
};
use crate::{
    station_model::{
        DiscoveryObservation, DriverInstance, DriverManifest, Network, Point, PointOwner,
    },
    BlockTypeRegistry,
};
use avic_security_core::niagara_permissions::NiagaraPermissionAction;
use avic_security_core::niagara_security_document::ValidatedNiagaraSecurity;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineeringTreeReadError {
    Store(DurableProjectStoreError),
    Transactional(String),
    Projection(TreeError),
    MissingSecurityDocument,
    AccessDenied,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationPointCatalog {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub application_revision: u64,
    pub station_revision: u64,
    pub point_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationNetworkDetails {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub application_revision: u64,
    pub station_revision: u64,
    pub network: Network,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationDriverDetails {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub application_revision: u64,
    pub station_revision: u64,
    pub network: Network,
    pub driver: DriverInstance,
    pub manifest: Option<DriverManifest>,
    pub points: Vec<Point>,
}

#[derive(Clone, Debug)]
enum EngineeringTreeStore {
    #[cfg(test)]
    Legacy(DurableProjectStore),
    Transactional(TransactionalEngineeringStore),
}

#[derive(Clone, Debug)]
pub struct EngineeringTreeReadService {
    store: EngineeringTreeStore,
    registry: BlockTypeRegistry,
}

impl EngineeringTreeReadService {
    fn transactional_store(
        &self,
    ) -> Result<&TransactionalEngineeringStore, EngineeringTreeReadError> {
        match &self.store {
            EngineeringTreeStore::Transactional(store) => Ok(store),
            #[cfg(test)]
            EngineeringTreeStore::Legacy(_) => {
                Err(EngineeringTreeReadError::MissingSecurityDocument)
            }
        }
    }

    /// Test-only adapter for exercising legacy import/read compatibility.
    /// Production builds cannot construct a Legacy Engineering Tree service.
    #[cfg(test)]
    pub fn new(store: DurableProjectStore, registry: BlockTypeRegistry) -> Self {
        Self {
            store: EngineeringTreeStore::Legacy(store),
            registry,
        }
    }

    /// Read the canonical Project + Station snapshot from one committed
    /// transaction manifest. No legacy current-file fallback is permitted.
    pub fn new_transactional(
        store: TransactionalEngineeringStore,
        registry: BlockTypeRegistry,
    ) -> Self {
        Self {
            store: EngineeringTreeStore::Transactional(store),
            registry,
        }
    }

    fn load_snapshot(
        &self,
        project_id: &str,
    ) -> Result<ProjectStationSnapshot, EngineeringTreeReadError> {
        match &self.store {
            #[cfg(test)]
            EngineeringTreeStore::Legacy(store) => store
                .load_project_station_snapshot(project_id, &self.registry)
                .map_err(EngineeringTreeReadError::Store),
            EngineeringTreeStore::Transactional(store) => {
                let current = store.load_current(&self.registry).map_err(
                    |error: EngineeringSnapshotStoreError| {
                        EngineeringTreeReadError::Transactional(format!("{error:?}"))
                    },
                )?;
                let Some((_transaction_id, snapshot, _actor)) = current else {
                    return Err(EngineeringTreeReadError::Store(
                        DurableProjectStoreError::NotFound(project_id.to_owned()),
                    ));
                };
                if snapshot.project.id != project_id {
                    return Err(EngineeringTreeReadError::Store(
                        DurableProjectStoreError::NotFound(project_id.to_owned()),
                    ));
                }
                Ok(ProjectStationSnapshot {
                    project: snapshot.project,
                    station_documents: snapshot.stations,
                })
            }
        }
    }

    /// Return a bounded page of direct children from one persisted snapshot.
    pub fn children(
        &self,
        project_id: &str,
        query: &TreeQuery,
    ) -> Result<TreePage, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        children_with_station_resources(&snapshot.project, &snapshot.station_documents, query)
            .map_err(EngineeringTreeReadError::Projection)
    }

    /// Search canonical Project and Station configuration from one snapshot.
    pub fn search(
        &self,
        project_id: &str,
        text: &str,
        limit: usize,
    ) -> Result<Vec<TreeNode>, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        search_with_station_resources(&snapshot.project, &snapshot.station_documents, text, limit)
            .map_err(EngineeringTreeReadError::Projection)
    }

    /// Read a bounded child page after server-side Niagara Read checks.
    /// The caller must pass role IDs resolved from a validated server session;
    /// browser-supplied role claims are never accepted here. Every visible node
    /// requires an explicit trusted object descriptor with a readable "name"
    /// slot. Missing descriptors deny access rather than inheriting allow.
    pub fn children_for_roles(
        &self,
        project_id: &str,
        query: &TreeQuery,
        role_ids: &BTreeSet<String>,
    ) -> Result<TreePage, EngineeringTreeReadError> {
        if query.limit == 0 || query.limit > MAX_PAGE_SIZE {
            return Err(EngineeringTreeReadError::Projection(
                TreeError::InvalidPageSize,
            ));
        }
        let store = self.transactional_store()?;
        let current = store
            .load_current_with_security_document(&self.registry)
            .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?;
        let Some((_generation, snapshot, _actor, Some(document))) = current else {
            return Err(EngineeringTreeReadError::MissingSecurityDocument);
        };
        if snapshot.project.id != project_id {
            return Err(EngineeringTreeReadError::Store(
                DurableProjectStoreError::NotFound(project_id.to_owned()),
            ));
        }
        let security = document
            .validate()
            .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?;
        let mut full_query = query.clone();
        full_query.offset = 0;
        full_query.limit = MAX_PAGE_SIZE;
        let page =
            children_with_station_resources(&snapshot.project, &snapshot.stations, &full_query)
                .map_err(EngineeringTreeReadError::Projection)?;
        if !can_read_tree_object(&security, role_ids, &query.parent_id) {
            return Err(EngineeringTreeReadError::AccessDenied);
        }
        let mut visible: Vec<TreeNode> = page
            .nodes
            .into_iter()
            .filter(|node| can_read_tree_object(&security, role_ids, &node.node_id))
            .collect();
        let total = visible.len();
        let nodes = visible
            .drain(..)
            .skip(query.offset)
            .take(query.limit)
            .collect();
        Ok(TreePage {
            parent_id: query.parent_id.clone(),
            offset: query.offset,
            limit: query.limit,
            total,
            nodes,
        })
    }

    /// Search only returns objects whose trusted descriptor grants Read.
    /// Search count and ordering are computed after authorization filtering.
    pub fn search_for_roles(
        &self,
        project_id: &str,
        text: &str,
        limit: usize,
        role_ids: &BTreeSet<String>,
    ) -> Result<Vec<TreeNode>, EngineeringTreeReadError> {
        // Match the untrusted HTTP query bounds before loading or projecting data.
        // A zero or oversized limit must never turn into an unbounded authorized search.
        if limit == 0 || limit > MAX_PAGE_SIZE {
            return Err(EngineeringTreeReadError::Projection(
                TreeError::InvalidPageSize,
            ));
        }
        let store = self.transactional_store()?;
        let current = store
            .load_current_with_security_document(&self.registry)
            .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?;
        let Some((_generation, snapshot, _actor, Some(document))) = current else {
            return Err(EngineeringTreeReadError::MissingSecurityDocument);
        };
        if snapshot.project.id != project_id {
            return Err(EngineeringTreeReadError::Store(
                DurableProjectStoreError::NotFound(project_id.to_owned()),
            ));
        }
        let security = document
            .validate()
            .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?;
        let results = search_with_station_resources(
            &snapshot.project,
            &snapshot.stations,
            text,
            MAX_PAGE_SIZE,
        )
        .map_err(EngineeringTreeReadError::Projection)?;
        Ok(results
            .into_iter()
            .filter(|node| can_read_tree_object(&security, role_ids, &node.node_id))
            .take(limit)
            .collect())
    }

    /// Breadcrumbs are all-or-nothing: no ancestor name is returned unless
    /// every node in the path has an explicit Read grant.
    pub fn breadcrumbs_for_roles(
        &self,
        project_id: &str,
        node_id: &str,
        role_ids: &BTreeSet<String>,
    ) -> Result<Vec<TreeNode>, EngineeringTreeReadError> {
        let store = self.transactional_store()?;
        let current = store
            .load_current_with_security_document(&self.registry)
            .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?;
        let Some((_generation, snapshot, _actor, Some(document))) = current else {
            return Err(EngineeringTreeReadError::MissingSecurityDocument);
        };
        if snapshot.project.id != project_id {
            return Err(EngineeringTreeReadError::Store(
                DurableProjectStoreError::NotFound(project_id.to_owned()),
            ));
        }
        let security = document
            .validate()
            .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?;
        let crumbs =
            breadcrumbs_with_station_resources(&snapshot.project, &snapshot.stations, node_id)
                .map_err(EngineeringTreeReadError::Projection)?;
        if crumbs
            .iter()
            .all(|node| can_read_tree_object(&security, role_ids, &node.node_id))
        {
            Ok(crumbs)
        } else {
            Err(EngineeringTreeReadError::AccessDenied)
        }
    }

    /// Resolve the canonical configured Point catalog for one Station.
    ///
    /// The catalog carries both Application and Station revisions so a live
    /// overlay can identify the configuration snapshot it was derived from.
    /// This is the authorization boundary for runtime overlays: callers must
    /// derive the requested Point set from persisted Station configuration,
    /// never accept arbitrary client-supplied Point IDs. Because Runtime reads
    /// occur on a separate owner queue, callers should re-read and compare
    /// these revisions after the live snapshot to reject configuration races.
    pub fn station_point_catalog(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
    ) -> Result<Option<StationPointCatalog>, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        let document = snapshot.station_documents.iter().find(|document| {
            document.project_id == project_id && document.application_id == application_id
        });
        let Some(document) = document else {
            return Ok(None);
        };
        let Some(station) = document
            .stations
            .iter()
            .find(|station| station.id == station_id)
        else {
            return Ok(None);
        };
        let mut point_ids: Vec<String> = station
            .points
            .iter()
            .map(|point| point.id.clone())
            .collect();
        point_ids.sort();
        point_ids.dedup();
        Ok(Some(StationPointCatalog {
            project_id: document.project_id.clone(),
            application_id: document.application_id.clone(),
            station_id: station.id.clone(),
            application_revision: document.application_revision,
            station_revision: station.revision,
            point_ids,
        }))
    }

    /// Read discovery evidence from the committed Station document.
    ///
    /// Observations remain separate from configured Devices. This method is
    /// intentionally read-only; commissioning requires a separate authorized,
    /// revision-checked command and cannot be triggered by reading the Inbox.
    /// Results are ordered newest-first, with the observation ID as a stable tie-breaker.
    pub fn station_discovery_inbox(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
    ) -> Result<Option<Vec<DiscoveryObservation>>, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        let Some(document) = snapshot.station_documents.iter().find(|document| {
            document.project_id == project_id && document.application_id == application_id
        }) else {
            return Ok(None);
        };
        if !document
            .stations
            .iter()
            .any(|station| station.id == station_id)
        {
            return Ok(None);
        }
        let mut observations = document.discovery_inbox.clone();
        observations.sort_by(|left, right| {
            right
                .observed_at_unix_ms
                .cmp(&left.observed_at_unix_ms)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(Some(observations))
    }

    /// Resolve one configured Network and its typed host-resource selection
    /// from a single committed Project/Station snapshot.
    pub fn station_network_details(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        network_id: &str,
    ) -> Result<Option<StationNetworkDetails>, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        let Some(document) = snapshot.station_documents.iter().find(|document| {
            document.project_id == project_id && document.application_id == application_id
        }) else {
            return Ok(None);
        };
        let Some(station) = document
            .stations
            .iter()
            .find(|station| station.id == station_id)
        else {
            return Ok(None);
        };
        let Some(network) = station
            .networks
            .iter()
            .find(|network| network.id == network_id)
        else {
            return Ok(None);
        };
        Ok(Some(StationNetworkDetails {
            project_id: document.project_id.clone(),
            application_id: document.application_id.clone(),
            station_id: station.id.clone(),
            application_revision: document.application_revision,
            station_revision: station.revision,
            network: network.clone(),
        }))
    }

    /// Resolve one configured Driver and its exact manifest from one persisted
    /// Project/Station snapshot. No Worker runtime state is inferred here.
    pub fn station_driver_details(
        &self,
        project_id: &str,
        application_id: &str,
        station_id: &str,
        network_id: &str,
        driver_id: &str,
    ) -> Result<Option<StationDriverDetails>, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        let Some(document) = snapshot.station_documents.iter().find(|document| {
            document.project_id == project_id && document.application_id == application_id
        }) else {
            return Ok(None);
        };
        let Some(station) = document
            .stations
            .iter()
            .find(|station| station.id == station_id)
        else {
            return Ok(None);
        };
        let Some(network) = station
            .networks
            .iter()
            .find(|network| network.id == network_id)
        else {
            return Ok(None);
        };
        let Some(driver) = network.drivers.iter().find(|driver| driver.id == driver_id) else {
            return Ok(None);
        };
        let manifest = document.driver_catalog.iter().find(|manifest| {
            manifest.id == driver.manifest_id && manifest.version == driver.manifest_version
        });
        Ok(Some(StationDriverDetails {
            project_id: document.project_id.clone(),
            application_id: document.application_id.clone(),
            station_id: station.id.clone(),
            application_revision: document.application_revision,
            station_revision: station.revision,
            network: network.clone(),
            driver: driver.clone(),
            manifest: manifest.cloned(),
            points: station
                .points
                .iter()
                .filter(|point| {
                    matches!(
                        &point.owner,
                        PointOwner::Physical {
                            network_id: owner_network,
                            driver_id: owner_driver,
                            ..
                        } if owner_network == network_id && owner_driver == driver_id
                    )
                })
                .cloned()
                .collect(),
        }))
    }

    /// Return root-first breadcrumbs from one persisted snapshot.
    pub fn breadcrumbs(
        &self,
        project_id: &str,
        node_id: &str,
    ) -> Result<Vec<TreeNode>, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        breadcrumbs_with_station_resources(&snapshot.project, &snapshot.station_documents, node_id)
            .map_err(EngineeringTreeReadError::Projection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        durable_project_store::DurableProjectStore,
        project_model::{Application, ApplicationKind, ExecutionTarget, SystemProject},
        standard_logic_block_registry,
        station_model::{
            Device, DriverInstance, DriverManifest, Network, NetworkConfiguration, NetworkKind,
            Point, PointAccess, PointDirection, PointOwner, PointValueType, ProtocolId,
            QualitySemantics, ScalarType, Station, StationDomainDocument, TransportBinding,
            TransportKind, UnitDimension, STATION_MODEL_SCHEMA_VERSION,
        },
        transactional_engineering_store::EngineeringConfigurationSnapshot,
        tree_api::{TreeNodeKind, DEFAULT_PAGE_SIZE},
        FbdGraph,
    };
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (BlockTypeRegistry, SystemProject, PathBuf) {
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
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "avic-tree-read-service-{}-{unique}",
            std::process::id()
        ));
        (registry, project, root)
    }

    fn station_fixture() -> StationDomainDocument {
        StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: "site-a".into(),
            application_id: "scada-app".into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![],
            stations: vec![Station {
                id: "station-a".into(),
                name: "Main Station".into(),
                revision: 1,
                networks: vec![],
                points: vec![Point {
                    id: "space.temp".into(),
                    name: "Space Temperature".into(),
                    revision: 1,
                    value_type: PointValueType {
                        scalar: ScalarType::F64,
                        dimension: UnitDimension::Temperature,
                        unit_code: "degC".into(),
                    },
                    direction: PointDirection::Input,
                    access: PointAccess::ReadOnly,
                    owner: PointOwner::Virtual,
                    quality_semantics: QualitySemantics::NotProvidedBySource,
                }],
            }],
            discovery_inbox: vec![],
        }
    }

    #[test]
    fn read_service_projects_committed_transactional_snapshot() {
        let (registry, project, root) = fixture();
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit(
                "transaction-1",
                None,
                &EngineeringConfigurationSnapshot {
                    project,
                    stations: vec![station_fixture()],
                    bindings: vec![],
                },
                "engineer-a",
                &registry,
            )
            .unwrap();
        let service = EngineeringTreeReadService::new_transactional(store, registry);

        let page = service
            .children(
                "site-a",
                &TreeQuery {
                    parent_id: "application/scada-app".into(),
                    offset: 0,
                    limit: DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(page
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::Station));
        assert_eq!(
            service.search("site-a", "Main Station", 20).unwrap().len(),
            1
        );
        assert_eq!(
            service
                .station_point_catalog("site-a", "scada-app", "station-a")
                .unwrap()
                .unwrap()
                .point_ids,
            vec!["space.temp"]
        );
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_service_projects_persisted_station_and_supports_search_and_breadcrumbs() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        store
            .create_station_domain(station_fixture(), "engineer-a", &registry)
            .unwrap();
        let service = EngineeringTreeReadService::new(store, registry);

        let page = service
            .children(
                "site-a",
                &TreeQuery {
                    parent_id: "application/scada-app".into(),
                    offset: 0,
                    limit: DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(page
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::Station));

        let matches = service.search("site-a", "Main Station", 20).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].kind, TreeNodeKind::Station);

        let breadcrumbs = service
            .breadcrumbs("site-a", "application/scada-app/station/station-a")
            .unwrap();
        assert_eq!(
            breadcrumbs.last().unwrap().node_id,
            "application/scada-app/station/station-a"
        );
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn station_network_details_returns_typed_configuration_and_revisions() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        let mut document = station_fixture();
        document.stations[0].networks.push(Network {
            id: "network-a".into(),
            name: "BACnet IP".into(),
            revision: 7,
            kind: NetworkKind::Ip,
            configuration: Some(NetworkConfiguration::Ip(
                crate::station_model::NetworkIpConfiguration {
                    adapter_id: Some("adapter-host-a".into()),
                },
            )),
            drivers: vec![],
        });
        store
            .create_station_domain(document, "engineer-a", &registry)
            .unwrap();
        let service = EngineeringTreeReadService::new(store, registry);

        let details = service
            .station_network_details("site-a", "scada-app", "station-a", "network-a")
            .unwrap()
            .unwrap();
        assert_eq!(details.application_revision, 1);
        assert_eq!(details.station_revision, 1);
        assert_eq!(details.network.revision, 7);
        assert_eq!(
            details.network.configuration,
            Some(NetworkConfiguration::Ip(
                crate::station_model::NetworkIpConfiguration {
                    adapter_id: Some("adapter-host-a".into()),
                }
            ))
        );
        assert!(service
            .station_network_details("site-a", "scada-app", "station-a", "missing")
            .unwrap()
            .is_none());

        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn station_point_ids_are_resolved_from_the_exact_persisted_station() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        store
            .create_station_domain(station_fixture(), "engineer-a", &registry)
            .unwrap();
        let service = EngineeringTreeReadService::new(store, registry);

        let catalog = service
            .station_point_catalog("site-a", "scada-app", "station-a")
            .unwrap()
            .unwrap();
        assert_eq!(catalog.point_ids, vec!["space.temp"]);
        assert_eq!(catalog.application_revision, 1);
        assert_eq!(catalog.station_revision, 1);
        assert!(service
            .station_point_catalog("site-a", "other-app", "station-a")
            .unwrap()
            .is_none());
        assert!(service
            .station_point_catalog("site-a", "scada-app", "missing-station")
            .unwrap()
            .is_none());

        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_service_never_synthesizes_missing_station_resources() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        let service = EngineeringTreeReadService::new(store, registry);

        let page = service
            .children(
                "site-a",
                &TreeQuery {
                    parent_id: "application/scada-app".into(),
                    offset: 0,
                    limit: DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(!page
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::Station));
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn driver_details_resolve_exact_manifest_transport_and_devices() {
        let (registry, project, root) = fixture();
        let store = DurableProjectStore::open(&root).unwrap();
        store.create(project, "engineer-a", &registry).unwrap();
        let mut document = station_fixture();
        document.driver_catalog.push(DriverManifest {
            id: "bacnet-ip".into(),
            version: 1,
            protocol: ProtocolId("bacnet".into()),
            supported_transports: vec![TransportKind::Ip],
        });
        document.stations[0].networks.push(Network {
            id: "building-lan".into(),
            name: "Building LAN".into(),
            revision: 4,
            kind: NetworkKind::Ip,
            configuration: None,
            drivers: vec![DriverInstance {
                id: "bacnet-main".into(),
                name: "BACnet/IP".into(),
                revision: 2,
                manifest_id: "bacnet-ip".into(),
                manifest_version: 1,
                transport: TransportBinding::Ip {
                    host: "10.10.10.2".into(),
                    port: 47808,
                },
                protocol_configuration: Some(
                    crate::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                        protocol_id: "bacnet".into(),
                        transport: crate::station_model::TransportKind::Ip,
                    },
                ),
                devices: vec![Device {
                    id: "ahu-1".into(),
                    name: "AHU Controller".into(),
                    revision: 1,
                    protocol_address: "device:1001".into(),
                    verified_identity: None,
                }],
            }],
        });
        document.stations[0].points.push(Point {
            id: "ahu-supply-temp".into(),
            name: "Supply Air Temperature".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: ScalarType::F32,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Input,
            access: PointAccess::ReadOnly,
            owner: PointOwner::Physical {
                network_id: "building-lan".into(),
                driver_id: "bacnet-main".into(),
                device_id: "ahu-1".into(),
                source_binding: "analog-input,1/present-value".into(),
            },
            quality_semantics: QualitySemantics::ReportedBySource,
        });
        store
            .create_station_domain(document, "engineer-a", &registry)
            .unwrap();
        let service = EngineeringTreeReadService::new(store, registry);
        let details = service
            .station_driver_details(
                "site-a",
                "scada-app",
                "station-a",
                "building-lan",
                "bacnet-main",
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            details.manifest.unwrap().protocol,
            ProtocolId("bacnet".into())
        );
        assert_eq!(
            details.driver.transport,
            TransportBinding::Ip {
                host: "10.10.10.2".into(),
                port: 47808,
            }
        );
        assert_eq!(
            details.driver.protocol_configuration,
            Some(
                crate::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                    protocol_id: "bacnet".into(),
                    transport: TransportKind::Ip,
                }
            )
        );
        assert_eq!(details.driver.devices[0].protocol_address, "device:1001");
        assert_eq!(details.points.len(), 1);
        assert_eq!(
            details.points[0].owner,
            PointOwner::Physical {
                network_id: "building-lan".into(),
                driver_id: "bacnet-main".into(),
                device_id: "ahu-1".into(),
                source_binding: "analog-input,1/present-value".into(),
            }
        );
        assert!(service
            .station_driver_details(
                "site-a",
                "scada-app",
                "station-a",
                "wrong-network",
                "bacnet-main",
            )
            .unwrap()
            .is_none());
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// One authorization rule is shared by children, search and breadcrumbs.
/// Object IDs are canonical TreeNode IDs; category/slot metadata comes only
/// from the committed Niagara security document.
fn can_read_tree_object(
    security: &ValidatedNiagaraSecurity,
    role_ids: &BTreeSet<String>,
    object_id: &str,
) -> bool {
    security
        .objects
        .authorize(
            &security.policy,
            role_ids,
            object_id,
            "name",
            NiagaraPermissionAction::Read,
        )
        .is_ok()
}

#[cfg(test)]
mod niagara_tree_authorization_tests {
    use super::*;
    use avic_security_core::niagara_permissions::{
        CategoryDefinition, NiagaraPermissionLevel, NiagaraRoleGrant,
    };
    use avic_security_core::niagara_security_document::NiagaraSecurityDocument;
    use avic_security_core::object_slot_security::ObjectSecurityDescriptor;
    use std::collections::BTreeMap;

    fn security() -> ValidatedNiagaraSecurity {
        NiagaraSecurityDocument {
            schema_version:
                avic_security_core::niagara_security_document::NIAGARA_SECURITY_SCHEMA_VERSION,
            categories: vec![CategoryDefinition {
                id: "tree".into(),
                parent_id: None,
            }],
            role_grants: vec![NiagaraRoleGrant {
                role_id: "operator".into(),
                category_id: "tree".into(),
                level: NiagaraPermissionLevel::Operator,
                action: NiagaraPermissionAction::Read,
            }],
            objects: vec![ObjectSecurityDescriptor {
                object_id: "application/app/station/main".into(),
                category_ids: vec!["tree".into()],
                slot_levels: BTreeMap::from([("name".into(), NiagaraPermissionLevel::Operator)]),
            }],
        }
        .validate()
        .unwrap()
    }

    #[test]
    fn tree_read_requires_a_trusted_object_descriptor_and_role_grant() {
        let security = security();
        let operator = BTreeSet::from(["operator".to_owned()]);
        let guest = BTreeSet::from(["guest".to_owned()]);
        assert!(can_read_tree_object(
            &security,
            &operator,
            "application/app/station/main"
        ));
        assert!(!can_read_tree_object(
            &security,
            &guest,
            "application/app/station/main"
        ));
        assert!(!can_read_tree_object(
            &security,
            &operator,
            "application/app/station/undocumented"
        ));
    }
}
