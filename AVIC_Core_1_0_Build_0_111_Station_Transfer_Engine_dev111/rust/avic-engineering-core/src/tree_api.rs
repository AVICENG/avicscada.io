//! Read-only, deterministic Engineering Tree projection over canonical project data.
//!
//! This first slice intentionally exposes only entities that exist in the
//! persisted model today. It does not synthesize Station/Network/Device/Point
//! nodes; those become visible only after their canonical domain model lands.
use crate::project_model::{Application, FbdPage, SystemProject};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use crate::station_tree_api::{
    breadcrumbs_with_station_resources, children_with_station_resources,
    search_with_station_resources,
};

pub const DEFAULT_PAGE_SIZE: usize = 100;
pub const MAX_PAGE_SIZE: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeNodeKind {
    Project,
    ApplicationsFolder,
    Application,
    FbdFolder,
    PagesFolder,
    Page,
    BlocksFolder,
    Block,
    ConnectionsFolder,
    Connection,
    Station,
    NetworksFolder,
    Network,
    BacnetNetwork,
    BacnetPortsFolder,
    BacnetPort,
    BacnetDeviceFolder,
    BacnetManager,
    DriverInstance,
    Device,
    PointsFolder,
    SchedulesFolder,
    Schedule,
    Calendar,
    NotificationClass,
    EventEnrollment,
    TrendLog,
    VirtualPointsFolder,
    DerivedPointsFolder,
    Point,
    DiscoveryInboxFolder,
    DiscoveryObservation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeCapability {
    Select,
    Open,
    Expand,
    Inspect,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigState {
    Configured,
    Structural,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeNode {
    /// Exact Niagara component type established by source descriptors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub niagara_component_type_id: Option<String>,
    /// All exact Niagara component/extension types composed on this node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub niagara_component_type_ids: Vec<String>,
    /// Source-declared agent/on registrations; these are evidence, not actions or RBAC grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub niagara_extensions: Vec<NiagaraTreeExtension>,
    pub node_id: String,
    pub parent_id: Option<String>,
    pub kind: TreeNodeKind,
    /// Present only for physical Device nodes; Unknown is explicit and safe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_origin: Option<crate::station_model::DeviceOrigin>,
    /// Protocol-native address from the canonical Station Device record or discovery observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_address: Option<String>,
    /// Canonical BACnet link-port identity and transport; populated only for port tree nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bacnet_port_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bacnet_port_transport: Option<crate::bacnet_port_contract::BacnetPortTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bacnet_port_enabled: Option<bool>,
    /// BACnet network number configured on this physical link port (0 is invalid).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bacnet_port_network_number: Option<u16>,
    /// Read-only discovery evidence; never implies that device identity is verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_observed_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_confidence_basis_points: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovery_identity_evidence: Vec<crate::station_model::IdentityEvidence>,
    pub display_name: String,
    pub has_children: bool,
    pub object_revision: u64,
    pub project_revision: u64,
    pub config_state: ConfigState,
    pub capabilities: Vec<TreeCapability>,
}

/// A Niagara agent/on registration projected as read-only source evidence.
/// It is not an executable AVIC command and grants no AVIC permission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraTreeExtension {
    pub stable_id: String,
    pub module_id: String,
    pub module_version: Option<String>,
    pub manager_name: String,
    pub class_name: Option<String>,
    pub required_permissions: Option<String>,
    pub source_path: Option<String>,
    pub source_blob_sha: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreePage {
    pub parent_id: String,
    pub offset: usize,
    pub limit: usize,
    pub total: usize,
    pub nodes: Vec<TreeNode>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeError {
    InvalidPageSize,
    UnknownNode(String),
    InvalidStationDocument(crate::station_model::StationModelError),
    WrongProject(String),
    UnknownApplication(String),
    DuplicateStationResource(String),
    StaleApplicationRevision { expected: u64, actual: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeQuery {
    pub parent_id: String,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Clone, Debug)]
struct Projection {
    nodes: BTreeMap<String, TreeNode>,
    children: BTreeMap<String, Vec<String>>,
}

impl Projection {
    fn new(project: &SystemProject) -> Self {
        let mut this = Self {
            nodes: BTreeMap::new(),
            children: BTreeMap::new(),
        };
        let root = project_id(project);
        this.add(node(
            root.clone(),
            None,
            TreeNodeKind::Project,
            project.name.clone(),
            !project.applications.is_empty(),
            project.revision,
            project.revision,
            ConfigState::Configured,
        ));
        let apps_folder = child_id(&root, "applications");
        this.add(node(
            apps_folder.clone(),
            Some(root.clone()),
            TreeNodeKind::ApplicationsFolder,
            "Applications".into(),
            !project.applications.is_empty(),
            project.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for app in &project.applications {
            this.add_application(project, app, &apps_folder);
        }
        this
    }

    fn add_application(&mut self, project: &SystemProject, app: &Application, parent: &str) {
        let id = application_id(app);
        self.add(node(
            id.clone(),
            Some(parent.into()),
            TreeNodeKind::Application,
            app.name.clone(),
            true,
            app.revision,
            project.revision,
            ConfigState::Configured,
        ));
        let fbd = child_id(&id, "fbd");
        self.add(node(
            fbd.clone(),
            Some(id.clone()),
            TreeNodeKind::FbdFolder,
            "FBD".into(),
            true,
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        let pages = child_id(&fbd, "pages");
        self.add(node(
            pages.clone(),
            Some(fbd.clone()),
            TreeNodeKind::PagesFolder,
            "Pages".into(),
            !app.pages.is_empty(),
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for page in &app.pages {
            self.add_page(project, app, page, &pages);
        }
        let blocks = child_id(&fbd, "blocks");
        self.add(node(
            blocks.clone(),
            Some(fbd.clone()),
            TreeNodeKind::BlocksFolder,
            "Blocks".into(),
            !app.graph.blocks.is_empty(),
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for block in &app.graph.blocks {
            let block_id = format!("{}/block/{}", id, block.id);
            self.add(node(
                block_id,
                Some(blocks.clone()),
                TreeNodeKind::Block,
                format!("{} ({})", block.id, block.type_id),
                false,
                app.revision,
                project.revision,
                ConfigState::Configured,
            ));
        }
        let connections = child_id(&fbd, "connections");
        self.add(node(
            connections.clone(),
            Some(fbd),
            TreeNodeKind::ConnectionsFolder,
            "Connections".into(),
            !app.graph.connections.is_empty(),
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for connection in &app.graph.connections {
            let connection_id = format!("{}/connection/{}", id, connection.id);
            self.add(node(
                connection_id,
                Some(connections.clone()),
                TreeNodeKind::Connection,
                format!(
                    "{}: {}.{} → {}.{}",
                    connection.id,
                    connection.source_block_id,
                    connection.source_port_id,
                    connection.target_block_id,
                    connection.target_port_id
                ),
                false,
                app.revision,
                project.revision,
                ConfigState::Configured,
            ));
        }
    }

    fn add_page(
        &mut self,
        project: &SystemProject,
        app: &Application,
        page: &FbdPage,
        parent: &str,
    ) {
        let id = format!("{}/page/{}", application_id(app), page.id);
        self.add(node(
            id,
            Some(parent.into()),
            TreeNodeKind::Page,
            page.label.clone(),
            false,
            app.revision,
            project.revision,
            ConfigState::Configured,
        ));
    }

    fn add(&mut self, node: TreeNode) {
        if let Some(parent) = &node.parent_id {
            self.children
                .entry(parent.clone())
                .or_default()
                .push(node.node_id.clone());
        }
        self.nodes.insert(node.node_id.clone(), node);
    }

    fn finish(&mut self) {
        for ids in self.children.values_mut() {
            ids.sort_by(|a, b| {
                let an = &self.nodes[a].display_name;
                let bn = &self.nodes[b].display_name;
                an.to_lowercase()
                    .cmp(&bn.to_lowercase())
                    .then_with(|| a.cmp(b))
            });
        }
    }
}

// This private constructor maps the explicit TreeNode fields one-to-one.
#[allow(clippy::too_many_arguments)]
fn node(
    node_id: String,
    parent_id: Option<String>,
    kind: TreeNodeKind,
    display_name: String,
    has_children: bool,
    object_revision: u64,
    project_revision: u64,
    config_state: ConfigState,
) -> TreeNode {
    let can_open = matches!(
        kind,
        TreeNodeKind::Application | TreeNodeKind::Page | TreeNodeKind::Block
    );
    let mut capabilities = vec![TreeCapability::Select, TreeCapability::Inspect];
    if has_children {
        capabilities.push(TreeCapability::Expand);
    }
    if can_open {
        capabilities.push(TreeCapability::Open);
    }
    TreeNode {
        node_id,
        parent_id,
        kind,
        niagara_component_type_id: None,
        niagara_component_type_ids: Vec::new(),
        niagara_extensions: Vec::new(),
        device_origin: None,
        protocol_address: None,
        bacnet_port_id: None,
        bacnet_port_network_number: None,
        bacnet_port_transport: None,
        bacnet_port_enabled: None,
        discovery_protocol: None,
        discovery_observed_at_unix_ms: None,
        discovery_confidence_basis_points: None,
        discovery_identity_evidence: Vec::new(),
        display_name,
        has_children,
        object_revision,
        project_revision,
        config_state,
        capabilities,
    }
}

fn project_id(project: &SystemProject) -> String {
    format!("project/{}", project.id)
}
fn application_id(app: &Application) -> String {
    format!("application/{}", app.id)
}
fn child_id(parent: &str, child: &str) -> String {
    format!("{parent}/{child}")
}

fn projection(project: &SystemProject) -> Projection {
    let mut p = Projection::new(project);
    p.finish();
    p
}

/// Return one bounded page of direct children. IDs are stable across renames
/// because they derive only from canonical object IDs and fixed structural keys.
pub fn children(project: &SystemProject, query: &TreeQuery) -> Result<TreePage, TreeError> {
    if query.limit == 0 || query.limit > MAX_PAGE_SIZE {
        return Err(TreeError::InvalidPageSize);
    }
    let p = projection(project);
    if !p.nodes.contains_key(&query.parent_id) {
        return Err(TreeError::UnknownNode(query.parent_id.clone()));
    }
    let ids = p
        .children
        .get(&query.parent_id)
        .cloned()
        .unwrap_or_default();
    let total = ids.len();
    let nodes = ids
        .iter()
        .skip(query.offset)
        .take(query.limit)
        .filter_map(|id| p.nodes.get(id).cloned())
        .collect();
    Ok(TreePage {
        parent_id: query.parent_id.clone(),
        offset: query.offset,
        limit: query.limit,
        total,
        nodes,
    })
}

/// Search only the canonical objects represented by this projection.
pub fn search(
    project: &SystemProject,
    text: &str,
    limit: usize,
) -> Result<Vec<TreeNode>, TreeError> {
    if limit == 0 || limit > MAX_PAGE_SIZE {
        return Err(TreeError::InvalidPageSize);
    }
    let needle = text.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(vec![]);
    }
    let p = projection(project);
    Ok(p.nodes
        .values()
        .filter(|n| {
            n.display_name.to_lowercase().contains(&needle)
                || n.node_id.to_lowercase().contains(&needle)
        })
        .take(limit)
        .cloned()
        .collect())
}

/// Return root-to-node path, including the requested node.
pub fn breadcrumbs(project: &SystemProject, node_id: &str) -> Result<Vec<TreeNode>, TreeError> {
    let p = projection(project);
    let mut path = Vec::new();
    let mut current = node_id;
    loop {
        let item = p
            .nodes
            .get(current)
            .ok_or_else(|| TreeError::UnknownNode(current.into()))?;
        path.push(item.clone());
        match item.parent_id.as_deref() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    path.reverse();
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project_model::{ApplicationKind, ExecutionTarget},
        FbdGraph,
    };

    fn fixture() -> SystemProject {
        SystemProject {
            id: "site-a".into(),
            name: "Site A".into(),
            revision: 7,
            applications: vec![Application {
                id: "scada-a".into(),
                name: "Main SCADA".into(),
                kind: ApplicationKind::Scada,
                target: ExecutionTarget::ScadaHost {
                    host_id: "host-a".into(),
                },
                revision: 3,
                graph: FbdGraph::default(),
                pages: vec![],
            }],
        }
    }

    #[test]
    fn exposes_only_entities_present_in_canonical_project_model() {
        let project = fixture();
        let root = children(
            &project,
            &TreeQuery {
                parent_id: "project/site-a".into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert_eq!(root.nodes[0].display_name, "Applications");
        let apps = children(
            &project,
            &TreeQuery {
                parent_id: "project/site-a/applications".into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert_eq!(apps.nodes[0].node_id, "application/scada-a");
        assert!(!search(&project, "BACnet", 50)
            .unwrap()
            .iter()
            .any(|node| node.kind == TreeNodeKind::Application));
    }

    #[test]
    fn pagination_is_bounded_and_reports_total() {
        let mut project = fixture();
        for index in 0..12 {
            let mut app = project.applications[0].clone();
            app.id = format!("scada-{index:02}");
            app.name = format!("SCADA {index:02}");
            project.applications.push(app);
        }
        project.applications.remove(0);
        let page = children(
            &project,
            &TreeQuery {
                parent_id: "project/site-a/applications".into(),
                offset: 4,
                limit: 3,
            },
        )
        .unwrap();
        assert_eq!(page.total, 12);
        assert_eq!(page.nodes.len(), 3);
        assert!(children(
            &project,
            &TreeQuery {
                parent_id: "project/site-a/applications".into(),
                offset: 0,
                limit: MAX_PAGE_SIZE + 1,
            }
        )
        .is_err());
    }

    #[test]
    fn breadcrumbs_are_canonical_and_ordered_root_first() {
        let path = breadcrumbs(&fixture(), "application/scada-a").unwrap();
        assert_eq!(path.first().unwrap().node_id, "project/site-a");
        assert_eq!(path.last().unwrap().node_id, "application/scada-a");
    }

    #[test]
    fn node_ids_do_not_change_when_display_names_change() {
        let mut project = fixture();
        let before = project_id(&project);
        project.name = "Renamed site".into();
        project.applications[0].name = "Renamed application".into();
        assert_eq!(before, project_id(&project));
        assert_eq!(
            application_id(&project.applications[0]),
            "application/scada-a"
        );
    }
}
