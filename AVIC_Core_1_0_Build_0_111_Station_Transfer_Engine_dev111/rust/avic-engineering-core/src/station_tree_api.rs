//! Station-aware Engineering Tree projection.
//!
//! This module joins validated Station configuration resources to the
//! canonical Project model. It is read-only: mutation, authorization and audit
//! belong to typed Engineering commands. Runtime telemetry is not projected.

use crate::modbus_profile_contract::{ModbusDriverProfile, ModbusDriverProfileDocument};
use crate::project_model::{Application, FbdPage, SystemProject};
use crate::station_model::{
    validate_station_document, Device, DiscoveryObservation, DriverInstance, Network, Point,
    PointOwner, Station, StationDomainDocument, StationModelError,
};
use crate::tree_api::{
    ConfigState, TreeCapability, TreeError, TreeNode, TreeNodeKind, TreePage, TreeQuery,
    MAX_PAGE_SIZE,
};
use crate::web_application::{PageValidationContext, WebApplicationDocument, WebPageNodeKind};
use std::collections::{BTreeMap, BTreeSet};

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
            self.add_network(project, app, station, network, &networks_id);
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
        for driver in &network.drivers {
            self.add_driver(project, app, station, network, driver, &network_id);
        }
    }

    fn add_driver(
        &mut self,
        project: &SystemProject,
        app: &Application,
        station: &Station,
        network: &Network,
        driver: &DriverInstance,
        parent: &str,
    ) {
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
            self.add_device(project, app, station, network, driver, device, &driver_id);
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
            !points.is_empty(),
            device.revision,
            project.revision,
            ConfigState::Configured,
        );
        device_node.device_origin = Some(device.origin);
        self.add(device_node);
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

    fn add_modbus_profiles(
        &mut self,
        project: &SystemProject,
        documents: &[StationDomainDocument],
        profiles: &[ModbusDriverProfileDocument],
    ) -> Result<(), TreeError> {
        for profile in profiles {
            let document = documents
                .iter()
                .find(|document| {
                    document.project_id == profile.project_id
                        && document.application_id == profile.application_id
                })
                .ok_or_else(|| {
                    TreeError::InvalidStationDocument(StationModelError::InvalidId(
                        "Modbus profile Station document is missing".into(),
                    ))
                })?;
            profile
                .validate_against(document, &profile.station_id)
                .map_err(|error| {
                    TreeError::InvalidStationDocument(StationModelError::InvalidId(format!(
                        "invalid Modbus profile: {error:?}"
                    )))
                })?;
            let station = document
                .stations
                .iter()
                .find(|station| station.id == profile.station_id)
                .ok_or_else(|| {
                    TreeError::InvalidStationDocument(StationModelError::InvalidId(
                        profile.station_id.clone(),
                    ))
                })?;
            let driver_parent = station
                .networks
                .iter()
                .find_map(|network| {
                    network
                        .drivers
                        .iter()
                        .find(|driver| driver.id == profile.driver_id)
                        .map(|_| {
                            format!(
                                "application/{}/station/{}/networks/network/{}/driver/{}",
                                profile.application_id, station.id, network.id, profile.driver_id
                            )
                        })
                })
                .ok_or_else(|| {
                    TreeError::InvalidStationDocument(StationModelError::InvalidId(
                        profile.driver_id.clone(),
                    ))
                })?;

            if let Some(driver_node) = self.nodes.get_mut(&driver_parent) {
                driver_node.has_children = true;
                if !driver_node.capabilities.contains(&TreeCapability::Expand) {
                    driver_node.capabilities.push(TreeCapability::Expand);
                }
            }
            let profile_node_id = format!("{driver_parent}/modbus-profile");
            let (profile_label, profile_has_children) = match &profile.profile {
                ModbusDriverProfile::Client { .. } => ("Modbus Client", true),
                ModbusDriverProfile::Server { .. } => ("Modbus Server", true),
                ModbusDriverProfile::TcpDevice => ("Modbus TCP Device", false),
                ModbusDriverProfile::TcpGateway => ("Modbus TCP Gateway", false),
                ModbusDriverProfile::TcpSlave => ("Modbus TCP Slave", false),
                ModbusDriverProfile::Slave => ("Modbus Slave", false),
                ModbusDriverProfile::Async => ("Modbus Async", false),
            };
            self.add(make_node(
                profile_node_id.clone(),
                Some(driver_parent),
                TreeNodeKind::ModbusProfile,
                profile_label.into(),
                profile_has_children,
                profile.revision,
                project.revision,
                ConfigState::Configured,
            ));

            match &profile.profile {
                ModbusDriverProfile::Client { poll_groups } => {
                    let folder_id = format!("{profile_node_id}/poll-groups");
                    self.add(make_node(
                        folder_id.clone(),
                        Some(driver_parent),
                        TreeNodeKind::ModbusPollGroupsFolder,
                        "Poll Groups".into(),
                        !poll_groups.is_empty(),
                        profile.revision,
                        project.revision,
                        ConfigState::Structural,
                    ));
                    for group in poll_groups {
                        self.add(make_node(
                            format!("{folder_id}/poll-group/{}", group.id),
                            Some(folder_id.clone()),
                            TreeNodeKind::ModbusPollGroup,
                            group.name.clone(),
                            false,
                            profile.revision,
                            project.revision,
                            ConfigState::Configured,
                        ));
                    }
                }
                ModbusDriverProfile::Server { register_ranges } => {
                    let folder_id = format!("{profile_node_id}/register-ranges");
                    self.add(make_node(
                        folder_id.clone(),
                        Some(driver_parent),
                        TreeNodeKind::ModbusRegisterRangesFolder,
                        "Register Ranges".into(),
                        !register_ranges.is_empty(),
                        profile.revision,
                        project.revision,
                        ConfigState::Structural,
                    ));
                    for range in register_ranges {
                        self.add(make_node(
                            format!("{folder_id}/register-range/{}", range.id),
                            Some(folder_id.clone()),
                            TreeNodeKind::ModbusRegisterRange,
                            format!(
                                "{} · Unit {} · {:?} · {}..{}",
                                range.name,
                                range.unit_id,
                                range.space,
                                range.start_address,
                                u32::from(range.start_address) + u32::from(range.count) - 1
                            ),
                            false,
                            profile.revision,
                            project.revision,
                            ConfigState::Configured,
                        ));
                    }
                }
                _ => {}
            }
        }
        Ok(())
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
            | TreeNodeKind::WebPage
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

/// Build the canonical Station tree plus persisted Web Application page resources.
///
/// Each document is paired with the point/graphic/asset validation context loaded
/// from the same committed engineering generation. No synthetic pages are created.
/// Build the canonical Station tree with persisted Web Application and
/// typed Modbus profile resources from the same committed generation.
fn build_index_with_web_applications_and_modbus_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
) -> Result<TreeIndex, TreeError> {
    let mut index =
        build_index_with_web_applications(project, station_documents, web_applications)?;
    index.add_modbus_profiles(project, station_documents, modbus_profiles)?;
    index.finish();
    Ok(index)
}
