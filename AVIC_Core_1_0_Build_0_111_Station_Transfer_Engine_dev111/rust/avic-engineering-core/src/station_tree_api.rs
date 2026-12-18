//! Station-aware Engineering Tree projection.
//!
//! This module joins validated Station configuration resources to the
//! canonical Project model. It is read-only: mutation, authorization and audit
//! belong to typed Engineering commands. Runtime telemetry is not projected.

use crate::bacnet_manager_contract::{
    manager_descriptors_for, BacnetManagerId, BacnetManagerOwner,
};
use crate::project_model::{Application, FbdPage, SystemProject};
use crate::station_model::{
    validate_station_document, Device, DiscoveryObservation, DriverInstance, Network, Point,
    PointOwner, Station, StationCalendar, StationDomainDocument, StationModelError,
    StationSchedule, StationScheduleKind,
};
use crate::tree_api::{
    ConfigState, TreeCapability, TreeError, TreeNode, TreeNodeKind, TreePage, TreeQuery,
    MAX_PAGE_SIZE,
};
use std::collections::{BTreeMap, BTreeSet};

fn bacnet_manager_tree_identity(id: BacnetManagerId) -> (&'static str, &'static str) {
    match id {
        BacnetManagerId::Device => ("device", "Device Manager"),
        BacnetManagerId::Point => ("point", "Point Manager"),
        BacnetManagerId::Config => ("config", "Config Manager"),
        BacnetManagerId::ScheduleImport => ("schedule-import", "Schedule Import Manager"),
        BacnetManagerId::ScheduleExport => ("schedule-export", "Schedule Export Manager"),
        BacnetManagerId::HistoryImport => ("history-import", "History Import Manager"),
        BacnetManagerId::Bdt => ("bdt", "BDT Manager"),
        BacnetManagerId::Fdt => ("fdt", "FDT Manager"),
        BacnetManagerId::NiagaraLogExport => {
            ("niagara-log-export-manager", "Niagara Log Export Manager")
        }
        BacnetManagerId::FileExport => ("file-export-manager", "File Export Manager"),
        BacnetManagerId::Export => ("export-manager", "Export Manager"),
        BacnetManagerId::ForeignDevice => ("foreign-device-manager", "Foreign Device Manager"),
    }
}

// Keep the canonical projection inputs together so driver nodes are built
// from one consistent Station/Network context.
struct DriverTreeContext<'a> {
    project: &'a SystemProject,
    app: &'a Application,
    document: &'a StationDomainDocument,
    station: &'a Station,
    network: &'a Network,
    parent: &'a str,
}

#[derive(Clone, Debug, Default)]
struct TreeIndex {
    nodes: BTreeMap<String, TreeNode>,
    children: BTreeMap<String, Vec<String>>,
}

impl TreeIndex {
    fn add(&mut self, node: TreeNode) {
        if let Some(parent) = &node.parent_id {
            self.children
                .entry(parent.clone())
                .or_default()
                .push(node.node_id.clone());
        }
        self.nodes.insert(node.node_id.clone(), node);
    }

    fn reparent(&mut self, node_id: &str, new_parent: &str) {
        if let Some(node) = self.nodes.get_mut(node_id) {
            if let Some(old_parent) = node.parent_id.clone() {
                if let Some(children) = self.children.get_mut(&old_parent) {
                    children.retain(|child| child != node_id);
                }
            }
            node.parent_id = Some(new_parent.to_owned());
            self.children
                .entry(new_parent.to_owned())
                .or_default()
                .push(node_id.to_owned());
        }
    }

    fn finish(&mut self) {
        for ids in self.children.values_mut() {
            ids.sort_by(|a, b| {
                let left = &self.nodes[a].display_name;
                let right = &self.nodes[b].display_name;
                left.to_lowercase()
                    .cmp(&right.to_lowercase())
                    .then_with(|| a.cmp(b))
            });
        }
    }

    fn add_project(&mut self, project: &SystemProject) {
        let root = format!("project/{}", project.id);
        self.add(make_node(
            root.clone(),
            None,
            TreeNodeKind::Project,
            project.name.clone(),
            !project.applications.is_empty(),
            project.revision,
            project.revision,
            ConfigState::Configured,
        ));
        let applications_id = format!("{root}/applications");
        self.add(make_node(
            applications_id.clone(),
            Some(root),
            TreeNodeKind::ApplicationsFolder,
            "Applications".into(),
            !project.applications.is_empty(),
            project.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for application in &project.applications {
            self.add_application(project, application, &applications_id);
        }
    }

    fn add_application(&mut self, project: &SystemProject, app: &Application, parent: &str) {
        let app_id = format!("application/{}", app.id);
        self.add(make_node(
            app_id.clone(),
            Some(parent.into()),
            TreeNodeKind::Application,
            app.name.clone(),
            true,
            app.revision,
            project.revision,
            ConfigState::Configured,
        ));
        self.add_fbd(project, app, &app_id);
    }

    fn add_fbd(&mut self, project: &SystemProject, app: &Application, parent: &str) {
        let app_id = format!("application/{}", app.id);
        let fbd_id = format!("{app_id}/fbd");
        self.add(make_node(
            fbd_id.clone(),
            Some(parent.into()),
            TreeNodeKind::FbdFolder,
            "FBD".into(),
            true,
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        let pages_id = format!("{fbd_id}/pages");
        self.add(make_node(
            pages_id.clone(),
            Some(fbd_id.clone()),
            TreeNodeKind::PagesFolder,
            "Pages".into(),
            !app.pages.is_empty(),
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for page in &app.pages {
            self.add_page(project, app, page, &pages_id);
        }
        let blocks_id = format!("{fbd_id}/blocks");
        self.add(make_node(
            blocks_id.clone(),
            Some(fbd_id.clone()),
            TreeNodeKind::BlocksFolder,
            "Blocks".into(),
            !app.graph.blocks.is_empty(),
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for block in &app.graph.blocks {
            let id = format!("{app_id}/block/{}", block.id);
            self.add(make_node(
                id,
                Some(blocks_id.clone()),
                TreeNodeKind::Block,
                format!("{} ({})", block.id, block.type_id),
                false,
                app.revision,
                project.revision,
                ConfigState::Configured,
            ));
        }
        let connections_id = format!("{fbd_id}/connections");
        self.add(make_node(
            connections_id.clone(),
            Some(fbd_id),
            TreeNodeKind::ConnectionsFolder,
            "Connections".into(),
            !app.graph.connections.is_empty(),
            app.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for connection in &app.graph.connections {
            let id = format!("{app_id}/connection/{}", connection.id);
            self.add(make_node(
                id,
                Some(connections_id.clone()),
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
        let id = format!("application/{}/page/{}", app.id, page.id);
        self.add(make_node(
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

    fn add_station_document(
        &mut self,
        project: &SystemProject,
        app: &Application,
        document: &StationDomainDocument,
    ) {
        for station in &document.stations {
            self.add_station(project, app, document, station);
        }
        // A SCADA/Controller Application normally owns one Station. When there
        // is exactly one, expose FBD beneath that Station in the navigation.
        if document.stations.len() == 1 {
            let station_id = format!("application/{}/station/{}", app.id, document.stations[0].id);
            self.reparent(&format!("application/{}/fbd", app.id), &station_id);
        }
    }

    fn add_station(
        &mut self,
        project: &SystemProject,
        app: &Application,
        document: &StationDomainDocument,
        station: &Station,
    ) {
        let app_node_id = format!("application/{}", app.id);
        let station_id = format!("{app_node_id}/station/{}", station.id);
        self.add(make_node(
            station_id.clone(),
            Some(app_node_id),
            TreeNodeKind::Station,
            station.name.clone(),
            true,
            station.revision,
            project.revision,
            ConfigState::Configured,
        ));

        let networks_id = format!("{station_id}/networks");
        self.add(make_node(
            networks_id.clone(),
            Some(station_id.clone()),
            TreeNodeKind::NetworksFolder,
            "Networks".into(),
            !station.networks.is_empty(),
            station.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for network in &station.networks {
            self.add_network(project, app, document, station, network, &networks_id);
        }

        let points_id = format!("{station_id}/points");
        self.add(make_node(
            points_id.clone(),
            Some(station_id.clone()),
            TreeNodeKind::PointsFolder,
            "Points".into(),
            true,
            station.revision,
            project.revision,
            ConfigState::Structural,
        ));
        let virtual_id = format!("{points_id}/virtual");
        let virtual_points: Vec<&Point> = station
            .points
            .iter()
            .filter(|point| matches!(&point.owner, PointOwner::Virtual))
            .collect();
        self.add(make_node(
            virtual_id.clone(),
            Some(points_id.clone()),
            TreeNodeKind::VirtualPointsFolder,
            "Virtual".into(),
            !virtual_points.is_empty(),
            station.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for point in virtual_points {
            self.add_point(project, app, station, point, &virtual_id);
        }

        let derived_id = format!("{points_id}/derived");
        let derived_points: Vec<&Point> = station
            .points
            .iter()
            .filter(|point| matches!(&point.owner, PointOwner::FbdDerived { .. }))
            .collect();
        self.add(make_node(
            derived_id.clone(),
            Some(points_id),
            TreeNodeKind::DerivedPointsFolder,
            "FBD Derived".into(),
            !derived_points.is_empty(),
            station.revision,
            project.revision,
            ConfigState::Structural,
        ));
        for point in derived_points {
            self.add_point(project, app, station, point, &derived_id);
        }

        if !station.schedules.is_empty() {
            let schedules_id = format!("{station_id}/schedules");
            self.add(make_node(
                schedules_id.clone(),
                Some(station_id.clone()),
                TreeNodeKind::SchedulesFolder,
                "Schedules".into(),
                true,
                station.revision,
                project.revision,
                ConfigState::Structural,
            ));
            for schedule in &station.schedules {
                let mut schedule_node = make_node(
                    format!("{schedules_id}/schedule/{}", schedule.id),
                    Some(schedules_id.clone()),
                    TreeNodeKind::Schedule,
                    schedule.name.clone(),
                    false,
                    schedule.revision,
                    project.revision,
                    ConfigState::Configured,
                );
                schedule_node.bacnet_device_instance = Some(schedule.device_instance);
                schedule_node.bacnet_object_type = Some(17);
                schedule_node.bacnet_object_instance = Some(schedule.object_instance);
                schedule_node.schedule_type = Some(
                    match schedule.kind {
                        StationScheduleKind::Boolean => "Boolean",
                        StationScheduleKind::Numeric => "Numeric",
                        StationScheduleKind::Enumerated => "Enumerated",
                        StationScheduleKind::String => "String",
                    }
                    .into(),
                );
                schedule_node.data_type = schedule.data_type.clone();
                schedule_node.description = schedule.description.clone();
                self.add(schedule_node);
            }
        }

        if !station.calendars.is_empty() {
            let calendars_id = format!("{station_id}/calendars");
            self.add(make_node(
                calendars_id.clone(),
                Some(station_id.clone()),
                TreeNodeKind::CalendarsFolder,
                "Calendars".into(),
                true,
                station.revision,
                project.revision,
                ConfigState::Structural,
            ));
            for calendar in &station.calendars {
                let mut calendar_node = make_node(
                    format!("{calendars_id}/calendar/{}", calendar.id),
                    Some(calendars_id.clone()),
                    TreeNodeKind::Calendar,
                    calendar.name.clone(),
                    false,
                    calendar.revision,
                    project.revision,
                    ConfigState::Configured,
                );
                calendar_node.bacnet_device_instance = Some(calendar.device_instance);
                calendar_node.bacnet_object_type = Some(6);
                calendar_node.bacnet_object_instance = Some(calendar.object_instance);
                calendar_node.description = calendar.description.clone();
                self.add(calendar_node);
            }
        }

        if !document.discovery_inbox.is_empty() {
            let inbox_id = format!("{station_id}/discovery-inbox");
            self.add(make_node(
                inbox_id.clone(),
                Some(station_id),
                TreeNodeKind::DiscoveryInboxFolder,
                "Discovery Inbox".into(),
                true,
                document.revision,
                project.revision,
                ConfigState::Structural,
            ));
            for observation in &document.discovery_inbox {
                self.add_observation(project, observation, &inbox_id, document.revision);
            }
        }
    }

    fn add_network(
        &mut self,
        project: &SystemProject,
        app: &Application,
        document: &StationDomainDocument,
        station: &Station,
        network: &Network,
        parent: &str,
    ) {
        let network_id = format!("{parent}/network/{}", network.id);
        self.add(make_node(
            network_id.clone(),
            Some(parent.into()),
            TreeNodeKind::Network,
            network.name.clone(),
            !network.drivers.is_empty(),
            network.revision,
            project.revision,
            ConfigState::Configured,
        ));
        let is_bacnet_network = network.drivers.iter().any(|driver| {
            document.driver_catalog.iter().any(|manifest| {
                manifest.id == driver.manifest_id
                    && manifest.version == driver.manifest_version
                    && manifest.protocol.0 == "bacnet"
            })
        });
        if is_bacnet_network {
            for descriptor in manager_descriptors_for(BacnetManagerOwner::BacnetNetwork) {
                let (_, label) = bacnet_manager_tree_identity(descriptor.id);
                self.add(make_node(
                    format!("{network_id}/manager/bacnet-device-manager"),
                    Some(network_id.clone()),
                    TreeNodeKind::BacnetManager,
                    label.into(),
                    false,
                    network.revision,
                    project.revision,
                    ConfigState::Structural,
                ));
            }
        }
        for driver in &network.drivers {
            self.add_driver(
                DriverTreeContext {
                    project,
                    app,
                    document,
                    station,
                    network,
                    parent: &network_id,
                },
                driver,
            );
        }
    }

    fn add_driver(&mut self, context: DriverTreeContext<'_>, driver: &DriverInstance) {
        let DriverTreeContext {
            project,
            app,
            document,
            station,
            network,
            parent,
        } = context;
        let driver_id = format!("{parent}/driver/{}", driver.id);
        let has_points = station.points.iter().any(|point| {
            matches!(
                &point.owner,
                PointOwner::Physical { driver_id: owner_driver, .. } if owner_driver == &driver.id
            )
        });
        self.add(make_node(
            driver_id.clone(),
            Some(parent.into()),
            TreeNodeKind::DriverInstance,
            driver.name.clone(),
            !driver.devices.is_empty() || has_points,
            driver.revision,
            project.revision,
            ConfigState::Configured,
        ));
        for device in &driver.devices {
            let is_bacnet_driver = document.driver_catalog.iter().any(|manifest| {
                manifest.id == driver.manifest_id
                    && manifest.version == driver.manifest_version
                    && manifest.protocol.0 == "bacnet"
            });
            self.add_device(
                project,
                app,
                station,
                network,
                driver,
                device,
                is_bacnet_driver,
                &driver_id,
            );
        }
    }

    // Each argument is a distinct validated domain object required to form the
    // canonical physical-device path; bundling them would obscure ownership.
    #[allow(clippy::too_many_arguments)]
    fn add_device(
        &mut self,
        project: &SystemProject,
        app: &Application,
        station: &Station,
        network: &Network,
        driver: &DriverInstance,
        device: &Device,
        is_bacnet_driver: bool,
        parent: &str,
    ) {
        let device_id = format!("{parent}/device/{}", device.id);
        let points: Vec<&Point> = station.points.iter().filter(|point| matches!(
            &point.owner,
            PointOwner::Physical { network_id, driver_id, device_id: owner_device, .. }
                if network_id == &network.id && driver_id == &driver.id && owner_device == &device.id
        )).collect();
        let mut device_node = make_node(
            device_id.clone(),
            Some(parent.into()),
            TreeNodeKind::Device,
            device.name.clone(),
            !points.is_empty() || is_bacnet_driver,
            device.revision,
            project.revision,
            ConfigState::Configured,
        );
        device_node.device_origin = Some(device.origin);
        device_node.protocol_address = Some(device.protocol_address.clone());
        self.add(device_node);

        // Niagara exposes these managers on BACnet device extensions. AVIC's
        // canonical Device currently aggregates those extensions, so project
        // their manager entries under the device without inventing Java objects.
        if is_bacnet_driver {
            for descriptor in
                manager_descriptors_for(BacnetManagerOwner::BacnetPointDeviceExtension)
                    .into_iter()
                    .chain(manager_descriptors_for(
                        BacnetManagerOwner::BacnetConfigDeviceExtension,
                    ))
                    .chain(manager_descriptors_for(
                        BacnetManagerOwner::BacnetScheduleDeviceExtension,
                    ))
                    .chain(manager_descriptors_for(
                        BacnetManagerOwner::BacnetHistoryDeviceExtension,
                    ))
            {
                let (slug, label) = bacnet_manager_tree_identity(descriptor.id);
                self.add(make_node(
                    format!("{device_id}/manager/bacnet-{slug}"),
                    Some(device_id.clone()),
                    TreeNodeKind::BacnetManager,
                    label.into(),
                    false,
                    device.revision,
                    project.revision,
                    ConfigState::Structural,
                ));
            }
        }
        for point in points {
            self.add_point(project, app, station, point, &device_id);
        }
    }

    fn add_point(
        &mut self,
        project: &SystemProject,
        app: &Application,
        station: &Station,
        point: &Point,
        parent: &str,
    ) {
        let id = format!("point/{}/{}/{}", app.id, station.id, point.id);
        self.add(make_node(
            id,
            Some(parent.into()),
            TreeNodeKind::Point,
            point.name.clone(),
            false,
            point.revision,
            project.revision,
            ConfigState::Configured,
        ));
    }

    fn add_observation(
        &mut self,
        project: &SystemProject,
        observation: &DiscoveryObservation,
        parent: &str,
        document_revision: u64,
    ) {
        let id = format!("{parent}/observation/{}", observation.id);
        let label = format!(
            "{} · {}",
            observation.protocol.0, observation.protocol_address
        );
        self.add(make_node(
            id,
            Some(parent.into()),
            TreeNodeKind::DiscoveryObservation,
            label,
            false,
            document_revision,
            project.revision,
            ConfigState::Structural,
        ));
    }
}

// This private constructor maps the explicit TreeNode fields one-to-one.
#[allow(clippy::too_many_arguments)]
fn make_node(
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
        TreeNodeKind::Application
            | TreeNodeKind::Station
            | TreeNodeKind::Network
            | TreeNodeKind::DriverInstance
            | TreeNodeKind::Device
            | TreeNodeKind::Point
            | TreeNodeKind::Page
            | TreeNodeKind::Block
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
        device_origin: None,
        protocol_address: None,
        bacnet_device_instance: None,
        bacnet_object_type: None,
        bacnet_object_instance: None,
        schedule_type: None,
        data_type: None,
        description: None,
        display_name,
        has_children,
        object_revision,
        project_revision,
        config_state,
        capabilities,
    }
}

fn validate_resources(
    project: &SystemProject,
    documents: &[StationDomainDocument],
) -> Result<(), TreeError> {
    let mut applications = BTreeSet::new();
    let mut station_ids = BTreeSet::new();
    for document in documents {
        validate_station_document(document).map_err(TreeError::InvalidStationDocument)?;
        if document.project_id != project.id {
            return Err(TreeError::WrongProject(document.project_id.clone()));
        }
        let application = project
            .applications
            .iter()
            .find(|application| application.id == document.application_id)
            .ok_or_else(|| TreeError::UnknownApplication(document.application_id.clone()))?;
        if application.revision != document.application_revision {
            return Err(TreeError::StaleApplicationRevision {
                expected: document.application_revision,
                actual: application.revision,
            });
        }
        if !applications.insert(document.application_id.as_str()) {
            return Err(TreeError::DuplicateStationResource(
                document.application_id.clone(),
            ));
        }
        for station in &document.stations {
            let key = format!("{}/{}", document.application_id, station.id);
            if !station_ids.insert(key.clone()) {
                return Err(TreeError::InvalidStationDocument(
                    StationModelError::InvalidId(key),
                ));
            }
        }
    }
    Ok(())
}

fn build_index(
    project: &SystemProject,
    documents: &[StationDomainDocument],
) -> Result<TreeIndex, TreeError> {
    validate_resources(project, documents)?;
    let mut index = TreeIndex::default();
    index.add_project(project);
    for document in documents {
        let app = project
            .applications
            .iter()
            .find(|application| application.id == document.application_id)
            .expect("validated Application reference");
        index.add_station_document(project, app, document);
    }
    index.finish();
    Ok(index)
}

/// Return one bounded page of direct children in the full Project/Station tree.
pub fn children_with_station_resources(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    query: &TreeQuery,
) -> Result<TreePage, TreeError> {
    if query.limit == 0 || query.limit > MAX_PAGE_SIZE {
        return Err(TreeError::InvalidPageSize);
    }
    let index = build_index(project, station_documents)?;
    if !index.nodes.contains_key(&query.parent_id) {
        return Err(TreeError::UnknownNode(query.parent_id.clone()));
    }
    let ids = index
        .children
        .get(&query.parent_id)
        .cloned()
        .unwrap_or_default();
    let total = ids.len();
    let nodes = ids
        .iter()
        .skip(query.offset)
        .take(query.limit)
        .filter_map(|id| index.nodes.get(id).cloned())
        .collect();
    Ok(TreePage {
        parent_id: query.parent_id.clone(),
        offset: query.offset,
        limit: query.limit,
        total,
        nodes,
    })
}

/// Search across canonical Project and Station configuration entities.
pub fn search_with_station_resources(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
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
    let index = build_index(project, station_documents)?;
    Ok(index
        .nodes
        .values()
        .filter(|node| {
            node.display_name.to_lowercase().contains(&needle)
                || node.node_id.to_lowercase().contains(&needle)
        })
        .take(limit)
        .cloned()
        .collect())
}

/// Return root-first breadcrumbs for a Project or Station node.
pub fn breadcrumbs_with_station_resources(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    node_id: &str,
) -> Result<Vec<TreeNode>, TreeError> {
    let index = build_index(project, station_documents)?;
    let mut path = Vec::new();
    let mut current = node_id;
    loop {
        let item = index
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
        station_model::{
            Device, DiscoveryObservation, DriverInstance, DriverManifest, IdentityEvidence,
            Network, NetworkKind, Point, PointAccess, PointDirection, PointOwner, PointValueType,
            ProtocolId, QualitySemantics, ScalarType, TransportBinding, TransportKind,
            UnitDimension,
        },
        tree_api::{TreeQuery, DEFAULT_PAGE_SIZE},
        FbdGraph,
    };

    fn project_fixture() -> SystemProject {
        SystemProject {
            id: "project-a".into(),
            name: "Project A".into(),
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

    fn station_fixture() -> StationDomainDocument {
        StationDomainDocument {
            schema_version: crate::station_model::STATION_MODEL_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "scada-a".into(),
            application_revision: 3,
            revision: 1,
            driver_catalog: vec![DriverManifest {
                id: "bacnet-ip".into(),
                version: 1,
                protocol: ProtocolId("bacnet".into()),
                supported_transports: vec![TransportKind::Ip],
            }],
            stations: vec![Station {
                id: "station-a".into(),
                name: "Main Station".into(),
                revision: 1,

                schedules: vec![],
                calendars: vec![],
                networks: vec![Network {
                    id: "network-a".into(),
                    name: "Building LAN".into(),
                    revision: 1,
                    kind: NetworkKind::Ip,
                    drivers: vec![DriverInstance {
                        id: "driver-a".into(),
                        name: "BACnet Driver".into(),
                        revision: 1,
                        manifest_id: "bacnet-ip".into(),
                        manifest_version: 1,
                        transport: TransportBinding::Ip {
                            host: "10.0.0.10".into(),
                            port: 47808,
                        },
                        bacnet_ports: vec![],
                        devices: vec![Device {
                            id: "device-a".into(),
                            name: "AHU Controller".into(),
                            revision: 1,
                            protocol_address: "device:1001".into(),
                            port_id: None,
                            origin: crate::station_model::DeviceOrigin::Unknown,
                            verified_identity: None,
                        }],
                    }],
                }],
                points: vec![
                    Point {
                        id: "physical-temp".into(),
                        name: "Supply Air Temperature".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::F64,
                            dimension: UnitDimension::Temperature,
                            unit_code: "degC".into(),
                        },
                        direction: PointDirection::Input,
                        access: PointAccess::ReadOnly,
                        owner: PointOwner::Physical {
                            network_id: "network-a".into(),
                            driver_id: "driver-a".into(),
                            device_id: "device-a".into(),
                            source_binding: "analog-input:1/present-value".into(),
                        },
                        quality_semantics: QualitySemantics::ReportedBySource,
                        bacnet_proxy: None,
                    },
                    Point {
                        id: "virtual-mode".into(),
                        name: "Occupied Mode".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::Bool,
                            dimension: UnitDimension::Dimensionless,
                            unit_code: "none".into(),
                        },
                        direction: PointDirection::Bidirectional,
                        access: PointAccess::ReadWrite,
                        owner: PointOwner::Virtual,
                        quality_semantics: QualitySemantics::NotProvidedBySource,
                        bacnet_proxy: None,
                    },
                    Point {
                        id: "derived-setpoint".into(),
                        name: "Supply Air Setpoint".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::F64,
                            dimension: UnitDimension::Temperature,
                            unit_code: "degC".into(),
                        },
                        direction: PointDirection::Output,
                        access: PointAccess::ReadOnly,
                        owner: PointOwner::FbdDerived {
                            application_id: "scada-a".into(),
                            block_id: "setpoint".into(),
                            port_id: "out".into(),
                        },
                        quality_semantics: QualitySemantics::DerivedFromInputs,
                        bacnet_proxy: None,
                    },
                ],
            }],
            discovery_inbox: vec![DiscoveryObservation {
                id: "observation-a".into(),
                source_driver_id: "driver-a".into(),
                protocol: ProtocolId("bacnet".into()),
                protocol_address: "device:2002".into(),
                port_id: None,
                origin: crate::station_model::DeviceOrigin::Unknown,
                observed_at_unix_ms: 1_800_000_000_000,
                confidence_basis_points: 8_000,
                identity_evidence: vec![IdentityEvidence {
                    id: "evidence-a".into(),
                    field: crate::station_model::IdentityField::VendorIdentifier,
                    value: "123".into(),
                    source: "bacnet-i-am".into(),
                }],
            }],
        }
    }

    #[test]
    fn station_tree_projects_imported_bacnet_schedules_and_calendars() {
        let project = project_fixture();
        let mut station = station_fixture();
        let station_record = &mut station.stations[0];
        station_record.schedules.push(StationSchedule {
            id: "schedule-occupied".into(),
            name: "Occupied Schedule".into(),
            revision: 2,
            device_instance: 1001,
            object_instance: 22,
            kind: StationScheduleKind::Boolean,
            data_type: Some("boolean".into()),
            description: Some("Weekly occupancy".into()),
            weekly_schedule: crate::bacnet_schedule_import::BacnetWeeklySchedule {
                days: vec![Vec::new(); 7],
            },
            exception_schedule_count: 0,
            exception_events: vec![],
        });
        station_record.calendars.push(StationCalendar {
            id: "calendar-holidays".into(),
            name: "Holiday Calendar".into(),
            revision: 3,
            device_instance: 1001,
            object_instance: 23,
            description: Some("Building holidays".into()),
            entries: vec![],
        });

        let station_id = "application/scada-a/station/station-a";
        let station_children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: station_id.into(),
                offset: 0,
                limit: 32,
            },
        )
        .unwrap();
        let schedules_folder = station_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::SchedulesFolder)
            .expect("imported Station Schedules folder");
        let calendars_folder = station_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::CalendarsFolder)
            .expect("imported Station Calendars folder");
        assert!(schedules_folder.has_children);
        assert!(calendars_folder.has_children);

        let schedules = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: schedules_folder.node_id.clone(),
                offset: 0,
                limit: 16,
            },
        )
        .unwrap();
        let schedule = schedules
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Schedule)
            .expect("imported BACnet Schedule node");
        assert_eq!(schedule.display_name, "Occupied Schedule");
        assert_eq!(schedule.object_revision, 2);
        assert_eq!(schedule.bacnet_device_instance, Some(1001));
        assert_eq!(schedule.bacnet_object_type, Some(17));
        assert_eq!(schedule.bacnet_object_instance, Some(22));
        assert_eq!(schedule.schedule_type.as_deref(), Some("Boolean"));
        assert_eq!(schedule.data_type.as_deref(), Some("boolean"));
        assert_eq!(schedule.description.as_deref(), Some("Weekly occupancy"));

        let calendars = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: calendars_folder.node_id.clone(),
                offset: 0,
                limit: 16,
            },
        )
        .unwrap();
        let calendar = calendars
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Calendar)
            .expect("imported BACnet Calendar node");
        assert_eq!(calendar.display_name, "Holiday Calendar");
        assert_eq!(calendar.object_revision, 3);
        assert_eq!(calendar.bacnet_device_instance, Some(1001));
        assert_eq!(calendar.bacnet_object_type, Some(6));
        assert_eq!(calendar.bacnet_object_instance, Some(23));
        assert_eq!(calendar.description.as_deref(), Some("Building holidays"));

        let search = search_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            "Occupied Schedule",
            20,
        )
        .unwrap();
        assert!(search.iter().any(|node| node.node_id == schedule.node_id));
        let breadcrumbs = breadcrumbs_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &schedule.node_id,
        )
        .unwrap();
        assert_eq!(breadcrumbs.last().unwrap().node_id, schedule.node_id);
    }

    #[test]
    fn bacnet_device_manager_is_projected_under_its_network_from_manifest_protocol() {
        let project = project_fixture();
        let station = station_fixture();
        let network_id = "application/scada-a/station/station-a/networks/network/network-a";
        let children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: network_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let manager = children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::BacnetManager)
            .expect("BACnet network must expose its Niagara Device Manager");
        let driver = children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::DriverInstance)
            .expect("BACnet network must expose its canonical Driver node");
        let driver_children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: driver.node_id.clone(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let device = driver_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Device)
            .expect("BACnet driver must expose its canonical Device node");
        assert_eq!(device.protocol_address.as_deref(), Some("device:1001"));
        assert_eq!(
            manager.node_id,
            format!("{network_id}/manager/bacnet-device-manager")
        );
        assert_eq!(manager.display_name, "Device Manager");
        assert!(!manager.capabilities.contains(&TreeCapability::Open));
    }

    #[test]
    fn bacnet_device_projects_only_its_extension_managers() {
        let project = project_fixture();
        let station = station_fixture();
        let device_id = "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a/device/device-a";
        let children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: device_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let manager_names: Vec<&str> = children
            .nodes
            .iter()
            .filter(|node| node.kind == TreeNodeKind::BacnetManager)
            .map(|node| node.display_name.as_str())
            .collect();
        for expected in [
            "Point Manager",
            "Config Manager",
            "Schedule Import Manager",
            "Schedule Export Manager",
            "History Import Manager",
        ] {
            assert!(
                manager_names.contains(&expected),
                "missing Niagara device-extension manager: {expected}"
            );
        }
        assert_eq!(manager_names.len(), 5);
    }

    #[test]
    fn non_bacnet_device_does_not_expose_bacnet_managers() {
        let project = project_fixture();
        let mut station = station_fixture();
        station.driver_catalog[0].protocol = crate::station_model::ProtocolId("modbus".into());
        station.discovery_inbox.clear();
        let device_id = "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a/device/device-a";
        let children = children_with_station_resources(
            &project,
            &[station],
            &TreeQuery {
                parent_id: device_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert!(!children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::BacnetManager));
    }

    #[test]
    fn exposes_only_persisted_station_entities() {
        let project = project_fixture();
        let station = station_fixture();
        let page = children_with_station_resources(
            &project,
            &[station],
            &TreeQuery {
                parent_id: "application/scada-a".into(),
                offset: 0,
                limit: DEFAULT_PAGE_SIZE,
            },
        )
        .unwrap();
        assert!(page
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::Station));
        assert!(!page
            .nodes
            .iter()
            .any(|node| node.display_name == "Unassigned"));
    }

    #[test]
    fn canonical_device_tree_preserves_trusted_simulator_and_real_origins() {
        let project = project_fixture();
        let driver_id =
            "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a";
        for (origin, expected) in [
            (crate::station_model::DeviceOrigin::Simulator, "simulator"),
            (
                crate::station_model::DeviceOrigin::RealDevice,
                "real_device",
            ),
        ] {
            let mut station = station_fixture();
            station.stations[0].networks[0].drivers[0].devices[0].origin = origin;
            let page = children_with_station_resources(
                &project,
                std::slice::from_ref(&station),
                &TreeQuery {
                    parent_id: driver_id.into(),
                    offset: 0,
                    limit: 20,
                },
            )
            .unwrap();
            let device = page
                .nodes
                .iter()
                .find(|node| node.kind == TreeNodeKind::Device)
                .expect("canonical Device node must be present");
            assert_eq!(device.device_origin, Some(origin));
            assert_eq!(
                serde_json::to_value(device).unwrap()["device_origin"],
                expected
            );
        }
    }

    #[test]
    fn physical_virtual_and_derived_points_keep_one_canonical_identity() {
        let project = project_fixture();
        let station = station_fixture();
        let device_id = "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a/device/device-a";
        let device_points = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: device_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let physical_points: Vec<&TreeNode> = device_points
            .nodes
            .iter()
            .filter(|node| node.kind == TreeNodeKind::Point)
            .collect();
        assert_eq!(physical_points.len(), 1);
        assert_eq!(
            physical_points[0].node_id,
            "point/scada-a/station-a/physical-temp"
        );

        let virtual_id = "application/scada-a/station/station-a/points/virtual";
        let virtual_points = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: virtual_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert_eq!(
            virtual_points.nodes[0].node_id,
            "point/scada-a/station-a/virtual-mode"
        );

        let derived_id = "application/scada-a/station/station-a/points/derived";
        let derived_points = children_with_station_resources(
            &project,
            &[station],
            &TreeQuery {
                parent_id: derived_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert_eq!(
            derived_points.nodes[0].node_id,
            "point/scada-a/station-a/derived-setpoint"
        );
    }

    #[test]
    fn fbd_is_nested_under_the_single_station_for_the_application() {
        let project = project_fixture();
        let station = station_fixture();
        let station_id = "application/scada-a/station/station-a";
        let children = children_with_station_resources(
            &project,
            &[station],
            &TreeQuery {
                parent_id: station_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert!(children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::FbdFolder));
    }

    #[test]
    fn discovery_observations_are_inbox_items_not_configured_devices() {
        let project = project_fixture();
        let station = station_fixture();
        let inbox = "application/scada-a/station/station-a/discovery-inbox";
        let items = children_with_station_resources(
            &project,
            &[station],
            &TreeQuery {
                parent_id: inbox.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert_eq!(items.nodes.len(), 1);
        assert_eq!(items.nodes[0].kind, TreeNodeKind::DiscoveryObservation);
        assert!(items.nodes[0].display_name.contains("device:2002"));
        assert!(!items.nodes[0].capabilities.contains(&TreeCapability::Open));
    }

    #[test]
    fn rejects_station_resources_from_wrong_or_stale_project_context() {
        let project = project_fixture();
        let mut station = station_fixture();
        station.application_revision = 2;
        assert!(matches!(
            children_with_station_resources(
                &project,
                &[station],
                &TreeQuery {
                    parent_id: "project/project-a".into(),
                    offset: 0,
                    limit: 20,
                }
            ),
            Err(TreeError::StaleApplicationRevision { .. })
        ));
    }

    #[test]
    fn breadcrumbs_and_search_include_station_topology() {
        let project = project_fixture();
        let station = station_fixture();
        let path = breadcrumbs_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            "point/scada-a/station-a/physical-temp",
        )
        .unwrap();
        assert_eq!(path.first().unwrap().node_id, "project/project-a");
        assert_eq!(path.last().unwrap().display_name, "Supply Air Temperature");
        assert_eq!(
            search_with_station_resources(&project, &[station], "BACnet Driver", 20)
                .unwrap()
                .len(),
            1
        );
    }
}
