//! Store-backed read service for the canonical Engineering Tree.
//!
//! The service obtains Project, Station and binding resources through one
//! committed TransactionalEngineeringStore manifest, then delegates projection
//! to the pure tree API. Legacy DurableProjectStore access exists only in tests.
//! It is transport-neutral: HTTP callers must enforce user authentication,
//! RBAC and request policy before invoking this read-only service.

#[cfg(test)]
use crate::durable_project_store::DurableProjectStore;
use crate::durable_project_store::DurableProjectStoreError;
use crate::modbus_profile_contract::ModbusDriverProfileDocument;
use crate::snmp_profile_contract::SnmpDriverProfileDocument;
use crate::station_tree_api::{
    breadcrumbs_with_station_web_applications_protocol_profiles_and_services,
    children_with_station_web_applications_protocol_profiles_and_services,
    search_with_station_web_applications_protocol_profiles_and_services,
};
use crate::transactional_engineering_store::{
    EngineeringSnapshotStoreError, TransactionalEngineeringStore,
};
use crate::tree_api::{TreeError, TreeNode, TreePage, TreeQuery};
use crate::{
    project_model::SystemProject,
    station_model::{DriverInstance, DriverManifest, Network, Point, PointOwner},
    web_application::{PageValidationContext, WebApplicationDocument},
    web_application_store::WebApplicationStoreError,
    BlockTypeRegistry,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineeringTreeReadError {
    Store(DurableProjectStoreError),
    Transactional(String),
    Projection(TreeError),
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
pub struct StationDriverDetails {
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub application_revision: u64,
    pub station_revision: u64,
    pub network: Network,
    pub driver: DriverInstance,
    pub manifest: Option<DriverManifest>,
    /// Exact Niagara component types represented by this configured driver.
    /// These are resolved from the persisted protocol profile, never inferred
    /// from a translated tree label or protocol name alone.
    pub manager_target_component_types: Vec<String>,
    pub points: Vec<Point>,
}

#[derive(Clone, Debug)]
struct LoadedEngineeringTreeSnapshot {
    project: SystemProject,
    station_documents: Vec<crate::station_model::StationDomainDocument>,
    modbus_profiles: Vec<ModbusDriverProfileDocument>,
    snmp_profiles: Vec<SnmpDriverProfileDocument>,
    station_services: Vec<crate::station_service_model::StationServicesDocument>,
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
    ) -> Result<LoadedEngineeringTreeSnapshot, EngineeringTreeReadError> {
        match &self.store {
            #[cfg(test)]
            EngineeringTreeStore::Legacy(store) => {
                let snapshot = store
                    .load_project_station_snapshot(project_id, &self.registry)
                    .map_err(EngineeringTreeReadError::Store)?;
                Ok(LoadedEngineeringTreeSnapshot {
                    project: snapshot.project,
                    station_documents: snapshot.station_documents,
                    modbus_profiles: vec![],
                    snmp_profiles: vec![],
                    station_services: vec![],
                })
            }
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
                Ok(LoadedEngineeringTreeSnapshot {
                    project: snapshot.project,
                    station_documents: snapshot.stations,
                    modbus_profiles: snapshot.modbus_profiles,
                    snmp_profiles: snapshot.snmp_profiles,
                    station_services: snapshot.station_services,
                })
            }
        }
    }

    /// Load station-scoped Web Application documents under the same project lock.
    /// Point references are validated against the committed Station snapshot.
    /// Graphic/asset references remain unavailable until their canonical stores are connected.
    fn load_web_applications(
        &self,
        snapshot: &LoadedEngineeringTreeSnapshot,
    ) -> Result<Vec<(WebApplicationDocument, PageValidationContext)>, EngineeringTreeReadError>
    {
        let store = match &self.store {
            EngineeringTreeStore::Transactional(store) => store
                .web_application_store()
                .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?,
            #[cfg(test)]
            EngineeringTreeStore::Legacy(_) => return Ok(vec![]),
        };

        let mut counts = BTreeMap::<&str, usize>::new();
        for document in &snapshot.station_documents {
            for station in &document.stations {
                *counts.entry(station.id.as_str()).or_default() += 1;
            }
        }

        let mut loaded = Vec::new();
        let mut visited = BTreeSet::new();
        for document in &snapshot.station_documents {
            for station in &document.stations {
                if !visited.insert(station.id.as_str()) {
                    continue;
                }
                let context = PageValidationContext {
                    station_id: station.id.clone(),
                    point_ids: station
                        .points
                        .iter()
                        .map(|point| point.id.clone())
                        .collect(),
                    graphic_document_ids: BTreeSet::new(),
                    asset_ids: BTreeSet::new(),
                };
                match store.load(&station.id, &context) {
                    Ok(web_document) => {
                        if counts.get(station.id.as_str()).copied().unwrap_or_default() != 1 {
                            return Err(EngineeringTreeReadError::Transactional(format!(
                                "Web Application station id is ambiguous: {}",
                                station.id
                            )));
                        }
                        loaded.push((web_document, context));
                    }
                    Err(WebApplicationStoreError::NotFound(_)) => {}
                    Err(error) => {
                        return Err(EngineeringTreeReadError::Transactional(format!(
                            "{error:?}"
                        )));
                    }
                }
            }
        }

        // Optimistic snapshot fence: if Project or Station changed while the
        // separately stored page document was being read, reject the mixed view.
        let transactional = match &self.store {
            EngineeringTreeStore::Transactional(store) => Some(store),
            #[cfg(test)]
            EngineeringTreeStore::Legacy(_) => None,
        };
        if let Some(transactional) = transactional {
            let current = transactional
                .load_current(&self.registry)
                .map_err(|error| EngineeringTreeReadError::Transactional(format!("{error:?}")))?;
            let Some((_generation, current, _actor)) = current else {
                return Err(EngineeringTreeReadError::Transactional(
                    "engineering snapshot disappeared while loading Web Applications".into(),
                ));
            };
            if current.project != snapshot.project || current.stations != snapshot.station_documents
            {
                return Err(EngineeringTreeReadError::Transactional(
                    "Project/Station snapshot changed while loading Web Applications".into(),
                ));
            }
        }

        Ok(loaded)
    }

    /// Return a bounded page of direct children from one persisted snapshot.
    pub fn children(
        &self,
        project_id: &str,
        query: &TreeQuery,
    ) -> Result<TreePage, EngineeringTreeReadError> {
        let snapshot = self.load_snapshot(project_id)?;
        let web_applications = self.load_web_applications(&snapshot)?;
        children_with_station_web_applications_protocol_profiles_and_services(
            &snapshot.project,
            &snapshot.station_documents,
            &web_applications,
            &snapshot.modbus_profiles,
            &snapshot.snmp_profiles,
            &snapshot.station_services,
            query,
        )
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
        let web_applications = self.load_web_applications(&snapshot)?;
        search_with_station_web_applications_protocol_profiles_and_services(
            &snapshot.project,
            &snapshot.station_documents,
            &web_applications,
            &snapshot.modbus_profiles,
            &snapshot.snmp_profiles,
            &snapshot.station_services,
            text,
            limit,
        )
        .map_err(EngineeringTreeReadError::Projection)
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
        let mut manager_target_component_types = Vec::new();
        if let Some(manifest) = manifest {
            match manifest.protocol.0.as_str() {
                "bacnet" => manager_target_component_types.push("bacnet:BacnetNetwork".to_owned()),
                "snmp" => manager_target_component_types.push("snmp:SnmpNetwork".to_owned()),
                "knx" => manager_target_component_types.push("knxnetIp:KnxNetwork".to_owned()),
                "modbus" => {
                    if let Some(profile) = snapshot.modbus_profiles.iter().find(|profile| {
                        profile.project_id == project_id
                            && profile.application_id == application_id
                            && profile.station_id == station_id
                            && profile.driver_id == driver_id
                    }) {
                        let component_type = match &profile.profile {
                            crate::modbus_profile_contract::ModbusDriverProfile::TcpDevice =>
                                Some("modbusTcp:ModbusTcpNetwork"),
                            crate::modbus_profile_contract::ModbusDriverProfile::TcpGateway =>
                                Some("modbusTcp:ModbusTcpGateway"),
                            crate::modbus_profile_contract::ModbusDriverProfile::TcpSlave =>
                                Some("modbusTcpSlave:ModbusTcpSlaveNetwork"),
                            crate::modbus_profile_contract::ModbusDriverProfile::Slave =>
                                Some("modbusSlave:ModbusSlaveNetwork"),
                            crate::modbus_profile_contract::ModbusDriverProfile::Async =>
                                Some("modbusAsync:ModbusAsyncNetwork"),
                            crate::modbus_profile_contract::ModbusDriverProfile::Client { .. }
                            | crate::modbus_profile_contract::ModbusDriverProfile::Server { .. } =>
                                None,
                        };
                        if let Some(component_type) = component_type {
                            manager_target_component_types.push(component_type.to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(Some(StationDriverDetails {
            project_id: document.project_id.clone(),
            application_id: document.application_id.clone(),
            station_id: station.id.clone(),
            application_revision: document.application_revision,
            station_revision: station.revision,
            network: network.clone(),
            driver: driver.clone(),
            manifest: manifest.cloned(),
            manager_target_component_types,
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
        let web_applications = self.load_web_applications(&snapshot)?;
        breadcrumbs_with_station_web_applications_protocol_profiles_and_services(
            &snapshot.project,
            &snapshot.station_documents,
            &web_applications,
            &snapshot.modbus_profiles,
            &snapshot.snmp_profiles,
            &snapshot.station_services,
            node_id,
        )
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
            Device, DriverInstance, DriverManifest, Network, NetworkKind, Point, PointAccess,
            PointDirection, PointOwner, PointValueType, ProtocolId, QualitySemantics, ScalarType,
            Station, StationDomainDocument, TransportBinding, TransportKind, UnitDimension,
            STATION_MODEL_SCHEMA_VERSION,
        },
        transactional_engineering_store::EngineeringConfigurationSnapshot,
        tree_api::{TreeNodeKind, DEFAULT_PAGE_SIZE},
        web_application::{
            PageDocument, PageElement, PageElementKind, PageValidationContext,
            WebApplicationDocument, WebPageNode, WebPageNodeKind, WEB_APPLICATION_SCHEMA_VERSION,
        },
        web_application_store::DurableWebApplicationStore,
        FbdGraph,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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
        // Windows CI clock granularity can make concurrent tests observe the
        // same timestamp. A process-local atomic suffix guarantees isolation.
        let sequence = FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "avic-tree-read-service-{}-{unique}-{sequence}",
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
                    modbus_profiles: vec![],
                    snmp_profiles: vec![],
                    station_services: vec![],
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
    fn read_service_projects_persisted_web_pages_under_station_graphics() {
        let (registry, project, root) = fixture();
        let store = TransactionalEngineeringStore::open(&root).unwrap();
        store
            .commit(
                "transaction-web-pages",
                None,
                &EngineeringConfigurationSnapshot {
                    project,
                    stations: vec![station_fixture()],
                    bindings: vec![],
                    modbus_profiles: vec![],
                    snmp_profiles: vec![],
                    station_services: vec![],
                },
                "engineer-a",
                &registry,
            )
            .unwrap();

        let web_store = DurableWebApplicationStore::open(&root).unwrap();
        let context = PageValidationContext {
            station_id: "station-a".into(),
            point_ids: ["space.temp".to_owned()].into_iter().collect(),
            graphic_document_ids: BTreeSet::new(),
            asset_ids: BTreeSet::new(),
        };
        let document = WebApplicationDocument {
            schema_version: WEB_APPLICATION_SCHEMA_VERSION,
            station_id: "station-a".into(),
            revision: 1,
            nodes: vec![
                WebPageNode {
                    id: "operator-site".into(),
                    station_id: "station-a".into(),
                    parent_id: None,
                    kind: WebPageNodeKind::Site,
                    name: "Operator Site".into(),
                    slug: None,
                    revision: 1,
                    page: None,
                },
                WebPageNode {
                    id: "ahu-overview".into(),
                    station_id: "station-a".into(),
                    parent_id: Some("operator-site".into()),
                    kind: WebPageNodeKind::Page,
                    name: "AHU Overview".into(),
                    slug: Some("ahu-overview".into()),
                    revision: 1,
                    page: Some(PageDocument {
                        title: "AHU Overview".into(),
                        width: 1280,
                        height: 720,
                        elements: vec![PageElement {
                            id: "space-temperature".into(),
                            kind: PageElementKind::PointValue,
                            x: 16,
                            y: 16,
                            width: 180,
                            height: 40,
                            text: None,
                            point_id: Some("space.temp".into()),
                            graphic_document_id: None,
                            asset_id: None,
                            href: None,
                        }],
                        graphic_document_ids: vec![],
                    }),
                },
            ],
        };
        web_store.create(document, "engineer-a", &context).unwrap();

        let service = EngineeringTreeReadService::new_transactional(store, registry);
        let station_id = "application/scada-app/station/station-a";
        let graphics = service
            .children(
                "site-a",
                &TreeQuery {
                    parent_id: station_id.into(),
                    offset: 0,
                    limit: DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert!(graphics
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::GraphicsFolder));

        let graphics_id = format!("{station_id}/graphics");
        let site = service
            .children(
                "site-a",
                &TreeQuery {
                    parent_id: graphics_id,
                    offset: 0,
                    limit: DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert_eq!(site.nodes.len(), 1);
        assert_eq!(site.nodes[0].kind, TreeNodeKind::WebSite);

        let page = service
            .children(
                "site-a",
                &TreeQuery {
                    parent_id: site.nodes[0].node_id.clone(),
                    offset: 0,
                    limit: DEFAULT_PAGE_SIZE,
                },
            )
            .unwrap();
        assert_eq!(page.nodes.len(), 1);
        assert_eq!(page.nodes[0].kind, TreeNodeKind::WebPage);
        assert_eq!(page.nodes[0].display_name, "AHU Overview");
        assert_eq!(
            service.search("site-a", "AHU Overview", 20).unwrap()[0].kind,
            TreeNodeKind::WebPage
        );
        let breadcrumbs = service
            .breadcrumbs("site-a", &page.nodes[0].node_id)
            .unwrap();
        assert_eq!(breadcrumbs.last().unwrap().kind, TreeNodeKind::WebPage);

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
                devices: vec![Device {
                    origin: crate::station_model::DeviceOrigin::Unknown,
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
        assert_eq!(details.driver.devices[0].protocol_address, "device:1001");
        assert_eq!(
            details.manager_target_component_types,
            vec!["bacnet:BacnetNetwork"]
        );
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
