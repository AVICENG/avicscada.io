//! Station-aware Engineering Tree projection.
//!
//! This module joins validated Station configuration resources to the
//! canonical Project model. It is read-only: mutation, authorization and audit
//! belong to typed Engineering commands. Runtime telemetry is not projected.

use crate::modbus_profile_contract::{ModbusDriverProfile, ModbusDriverProfileDocument};
use crate::project_model::{Application, FbdPage, SystemProject};
use crate::snmp_profile_contract::SnmpDriverProfileDocument;
use crate::station_model::{
    validate_station_document, Device, DiscoveryObservation, DriverInstance, Network, Point,
    PointOwner, Station, StationDomainDocument, StationModelError,
};
use crate::station_service_model::{validate_station_services, StationServicesDocument};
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
            self.add_point(project, app, station, point, &virtual_id, None);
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
            self.add_point(project, app, station, point, &derived_id, None);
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
        // The generic Network resource is transport/configuration metadata.
        // Navigator exposes the protocol network directly under Station/Networks.
        let network_id = format!("{parent}/network/{}", network.id);
        for driver in &network.drivers {
            self.add_driver(
                project,
                app,
                document,
                station,
                network,
                driver,
                parent,
                &network_id,
            );
        }
    }

    // Project, Application, Station, Network and Driver remain separate
    // canonical scopes; parent and identity_parent intentionally differ because
    // Navigator hides the generic transport grouping.
    #[allow(clippy::too_many_arguments)]
    fn add_driver(
        &mut self,
        project: &SystemProject,
        app: &Application,
        document: &StationDomainDocument,
        station: &Station,
        network: &Network,
        driver: &DriverInstance,
        parent: &str,
        identity_parent: &str,
    ) {
        let driver_id = format!("{identity_parent}/driver/{}", driver.id);
        let has_points = station.points.iter().any(|point| {
            matches!(
                &point.owner,
                PointOwner::Physical { driver_id: owner_driver, .. } if owner_driver == &driver.id
            )
        });
        let manifest = document
            .driver_catalog
            .iter()
            .find(|item| item.id == driver.manifest_id && item.version == driver.manifest_version);
        let protocol = manifest.map(|item| item.protocol.0.as_str()).unwrap_or("");
        // The driver manifest determines the visible protocol-network kind.
        // The generic Network remains transport/configuration metadata and is
        // intentionally omitted from the Navigator hierarchy.
        let (driver_kind, device_folder_kind, folder_name) = match protocol {
            "bacnet" => (
                TreeNodeKind::BacnetNetwork,
                Some(TreeNodeKind::BacnetDeviceFolder),
                "Devices",
            ),
            "modbus" => (TreeNodeKind::ModbusNetwork, None, ""),
            "snmp" => (
                TreeNodeKind::SnmpNetwork,
                Some(TreeNodeKind::SnmpDeviceFolder),
                "Device Folder",
            ),
            "knx" => (
                TreeNodeKind::KnxNetwork,
                Some(TreeNodeKind::KnxDeviceFolder),
                "Devices",
            ),
            _ => (TreeNodeKind::DriverInstance, None, ""),
        };
        let mut driver_node = make_node(
            driver_id.clone(),
            Some(parent.into()),
            driver_kind,
            driver.name.clone(),
            !driver.devices.is_empty() || has_points || device_folder_kind.is_some(),
            driver.revision,
            project.revision,
            ConfigState::Configured,
        );
        if protocol == "bacnet" {
            attach_niagara_extensions(&mut driver_node, "bacnet:BacnetNetwork");
        } else if protocol == "snmp" {
            attach_niagara_extensions(&mut driver_node, "snmp:SnmpNetwork");
        } else if protocol == "knx" {
            attach_niagara_extensions(&mut driver_node, "knxnetIp:KnxNetwork");
        }
        self.add(driver_node);
        let device_parent = if let Some(folder_kind) = device_folder_kind {
            let folder = format!("{driver_id}/devices");
            let is_bacnet_device_folder = matches!(&folder_kind, TreeNodeKind::BacnetDeviceFolder);
            let mut folder_node = make_node(
                folder.clone(),
                Some(driver_id.clone()),
                folder_kind,
                folder_name.into(),
                !driver.devices.is_empty(),
                driver.revision,
                project.revision,
                ConfigState::Structural,
            );
            if protocol == "bacnet" && is_bacnet_device_folder {
                attach_niagara_extensions(&mut folder_node, "bacnet:BacnetDeviceFolder");
                attach_niagara_extensions(&mut folder_node, "bacnet:BacnetConfigFolder");
            } else if protocol == "snmp" {
                attach_niagara_extensions(&mut folder_node, "snmp:SnmpDeviceFolder");
            } else if protocol == "knx" {
                attach_niagara_extensions(&mut folder_node, "knxnetIp:KnxDeviceFolder");
            }
            self.add(folder_node);
            folder
        } else {
            driver_id.clone()
        };
        for device in &driver.devices {
            self.add_device(
                project,
                app,
                station,
                network,
                driver,
                device,
                &device_parent,
                protocol == "bacnet",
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
        parent: &str,
        is_bacnet: bool,
    ) {
        // Keep canonical device identity independent of its Navigator folder.
        let device_id = format!(
            "application/{}/station/{}/networks/network/{}/driver/{}/device/{}",
            app.id, station.id, network.id, driver.id, device.id
        );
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
        if is_bacnet {
            attach_niagara_extensions(&mut device_node, "bacnet:BacnetPointDeviceExt");
            attach_niagara_extensions(&mut device_node, "bacnet:BacnetConfigDeviceExt");
        }
        self.add(device_node);
        if !points.is_empty() {
            let points_folder_id = format!("{device_id}/points");
            let mut points_folder = make_node(
                points_folder_id.clone(),
                Some(device_id.clone()),
                TreeNodeKind::PointsFolder,
                "Points".into(),
                true,
                device.revision,
                project.revision,
                ConfigState::Structural,
            );
            if is_bacnet {
                attach_niagara_extensions(&mut points_folder, "bacnet:BacnetPointFolder");
            }
            self.add(points_folder);
            for point in points {
                self.add_point(project, app, station, point, &points_folder_id, None);
            }
        }
    }

    fn add_point(
        &mut self,
        project: &SystemProject,
        app: &Application,
        station: &Station,
        point: &Point,
        parent: &str,
        niagara_component_type: Option<&str>,
    ) {
        let id = format!("point/{}/{}/{}", app.id, station.id, point.id);
        let mut point_node = make_node(
            id,
            Some(parent.into()),
            TreeNodeKind::Point,
            point.name.clone(),
            false,
            point.revision,
            project.revision,
            ConfigState::Configured,
        );
        if let Some(component_type) = niagara_component_type {
            attach_niagara_extensions(&mut point_node, component_type);
        }
        self.add(point_node);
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

            let driver_component_type = match &profile.profile {
                ModbusDriverProfile::TcpDevice => Some("modbusTcp:ModbusTcpNetwork"),
                ModbusDriverProfile::TcpGateway => Some("modbusTcp:ModbusTcpGateway"),
                ModbusDriverProfile::TcpSlave => Some("modbusTcpSlave:ModbusTcpSlaveNetwork"),
                ModbusDriverProfile::Slave => Some("modbusSlave:ModbusSlaveNetwork"),
                ModbusDriverProfile::Client { .. }
                | ModbusDriverProfile::Server { .. }
                | ModbusDriverProfile::Async => None,
            };
            if let Some(component_type) = driver_component_type {
                if let Some(driver_node) = self.nodes.get_mut(&driver_parent) {
                    attach_niagara_extensions(driver_node, component_type);
                }
            }

            let point_component_types = match &profile.profile {
                ModbusDriverProfile::Client { .. } => Some((
                    "modbusCore:ModbusClientPointDeviceExt",
                    "modbusCore:ModbusClientPointFolder",
                )),
                ModbusDriverProfile::Server { .. } => Some((
                    "modbusCore:ModbusServerPointDeviceExt",
                    "modbusCore:ModbusServerPointFolder",
                )),
                _ => None,
            };
            if let Some((device_type, folder_type)) = point_component_types {
                for network in &station.networks {
                    for driver in network
                        .drivers
                        .iter()
                        .filter(|driver| driver.id == profile.driver_id)
                    {
                        for device in &driver.devices {
                            let device_node_id = format!(
                                "application/{}/station/{}/networks/network/{}/driver/{}/device/{}",
                                profile.application_id,
                                station.id,
                                network.id,
                                driver.id,
                                device.id
                            );
                            if let Some(device_node) = self.nodes.get_mut(&device_node_id) {
                                attach_niagara_extensions(device_node, device_type);
                            }
                            let points_folder_id = format!("{device_node_id}/points");
                            if let Some(points_folder) = self.nodes.get_mut(&points_folder_id) {
                                attach_niagara_extensions(points_folder, folder_type);
                            }
                        }
                    }
                }
            }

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
                ModbusDriverProfile::Async => ("Modbus Async", true),
            };
            self.add(make_node(
                profile_node_id.clone(),
                Some(driver_parent.clone()),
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
                        Some(profile_node_id.clone()),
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
                        Some(profile_node_id.clone()),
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
                ModbusDriverProfile::Async => {
                    let network_id = format!("{profile_node_id}/network");
                    let mut network_node = make_node(
                        network_id.clone(),
                        Some(profile_node_id.clone()),
                        TreeNodeKind::ModbusAsyncNetwork,
                        "Modbus Async Network".into(),
                        true,
                        profile.revision,
                        project.revision,
                        ConfigState::Configured,
                    );
                    attach_niagara_extensions(&mut network_node, "modbusAsync:ModbusAsyncNetwork");
                    self.add(network_node);
                    let mut device_folder = make_node(
                        format!("{network_id}/devices"),
                        Some(network_id),
                        TreeNodeKind::ModbusAsyncDeviceFolder,
                        "Devices".into(),
                        false,
                        profile.revision,
                        project.revision,
                        ConfigState::Structural,
                    );
                    attach_niagara_extensions(
                        &mut device_folder,
                        "modbusAsync:ModbusAsyncDeviceFolder",
                    );
                    self.add(device_folder);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn add_snmp_profiles(
        &mut self,
        project: &SystemProject,
        documents: &[StationDomainDocument],
        profiles: &[SnmpDriverProfileDocument],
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
                        "SNMP profile Station document is missing".into(),
                    ))
                })?;
            profile
                .validate_against(document, &profile.station_id)
                .map_err(|error| {
                    TreeError::InvalidStationDocument(StationModelError::InvalidId(format!(
                        "invalid SNMP profile: {error:?}"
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

            let profile_id = format!("{driver_parent}/snmp-profile");
            self.add(make_node(
                profile_id.clone(),
                Some(driver_parent.clone()),
                TreeNodeKind::SnmpProfile,
                "SNMP Profile".into(),
                true,
                profile.revision,
                project.revision,
                ConfigState::Configured,
            ));

            // SNMP targets are devices managed by SnmpDeviceManager and
            // belong in the Network's Device Folder, not under its profile.
            let devices_id = format!("{driver_parent}/devices");
            for target in &profile.targets {
                let mut device_node = make_node(
                    format!("{devices_id}/target/{}", target.id),
                    Some(devices_id.clone()),
                    TreeNodeKind::SnmpDevice,
                    format!(
                        "{} · {}:{} · {:?}",
                        target.name, target.host, target.port, target.version
                    ),
                    false,
                    profile.revision,
                    project.revision,
                    ConfigState::Configured,
                );
                // Niagara device extensions are attached to the physical target,
                // while point folders/tables remain separate child components.
                attach_niagara_extensions(&mut device_node, "snmp:SnmpPointDeviceExt");
                attach_niagara_extensions(&mut device_node, "snmp:SnmpObjectDeviceExt");
                attach_niagara_extensions(&mut device_node, "snmp:SnmpAlarmDeviceExt");
                self.add(device_node);
            }

            let points_id = format!("{profile_id}/point-bindings");
            let mut points_folder_node = make_node(
                points_id.clone(),
                Some(profile_id.clone()),
                TreeNodeKind::SnmpPointsFolder,
                "Point Bindings".into(),
                !profile.point_bindings.is_empty(),
                profile.revision,
                project.revision,
                ConfigState::Structural,
            );
            attach_niagara_extensions(&mut points_folder_node, "snmp:SnmpPointFolder");
            self.add(points_folder_node);
            for binding in &profile.point_bindings {
                self.add(make_node(
                    format!("{points_id}/point/{}", binding.id),
                    Some(points_id.clone()),
                    TreeNodeKind::SnmpPointBinding,
                    format!("{} · {}", binding.point_id, binding.oid),
                    false,
                    profile.revision,
                    project.revision,
                    ConfigState::Configured,
                ));
            }

            let tables_id = format!("{profile_id}/tables");
            self.add(make_node(
                tables_id.clone(),
                Some(profile_id.clone()),
                TreeNodeKind::SnmpTablesFolder,
                "Tables".into(),
                !profile.tables.is_empty(),
                profile.revision,
                project.revision,
                ConfigState::Structural,
            ));
            for table in &profile.tables {
                let mut table_node = make_node(
                    format!("{tables_id}/table/{}", table.id),
                    Some(tables_id.clone()),
                    TreeNodeKind::SnmpTable,
                    table.name.clone(),
                    false,
                    profile.revision,
                    project.revision,
                    ConfigState::Configured,
                );
                attach_niagara_extensions(&mut table_node, "snmp:SnmpTable");
                self.add(table_node);
            }

            let mut trap_node = make_node(
                format!("{profile_id}/trap"),
                Some(profile_id.clone()),
                TreeNodeKind::SnmpTrapProfile,
                if profile.trap.enabled {
                    "Trap Listener · Enabled"
                } else {
                    "Trap Listener · Disabled"
                }
                .into(),
                false,
                profile.revision,
                project.revision,
                ConfigState::Configured,
            );
            attach_niagara_extensions(&mut trap_node, "snmp:SnmpAlarmDeviceExt");
            self.add(trap_node);
            let mut export_node = make_node(
                format!("{profile_id}/export"),
                Some(profile_id),
                TreeNodeKind::SnmpExportProfile,
                if profile.export.enabled {
                    "Export · Enabled"
                } else {
                    "Export · Disabled"
                }
                .into(),
                false,
                profile.revision,
                project.revision,
                ConfigState::Configured,
            );
            attach_niagara_extensions(&mut export_node, "snmp:SnmpExportFolder");
            self.add(export_node);
        }
        Ok(())
    }

    fn add_station_services(
        &mut self,
        project: &SystemProject,
        station_documents: &[StationDomainDocument],
        services_documents: &[StationServicesDocument],
    ) -> Result<(), TreeError> {
        let mut seen_stations = BTreeSet::new();
        for services in services_documents {
            let scope = (
                services.project_id.as_str(),
                services.application_id.as_str(),
                services.station_id.as_str(),
            );
            if !seen_stations.insert(scope) {
                return Err(TreeError::InvalidStationDocument(
                    StationModelError::InvalidId(format!(
                        "duplicate Station services document for {}",
                        services.station_id
                    )),
                ));
            }
            let document = station_documents
                .iter()
                .find(|document| {
                    document.project_id == services.project_id
                        && document.application_id == services.application_id
                })
                .ok_or_else(|| {
                    TreeError::InvalidStationDocument(StationModelError::InvalidId(
                        "Station services parent document is missing".into(),
                    ))
                })?;
            validate_station_services(document, services).map_err(|error| {
                TreeError::InvalidStationDocument(StationModelError::InvalidId(format!(
                    "invalid Station services document: {error:?}"
                )))
            })?;
            if services.histories.is_empty() && services.schedules.is_empty() {
                continue;
            }

            let station_id = format!(
                "application/{}/station/{}",
                services.application_id, services.station_id
            );
            if !self.nodes.contains_key(&station_id) {
                return Err(TreeError::InvalidStationDocument(
                    StationModelError::InvalidId(format!(
                        "Station services target is missing: {}",
                        services.station_id
                    )),
                ));
            }
            if let Some(node) = self.nodes.get_mut(&station_id) {
                node.has_children = true;
                if !node.capabilities.contains(&TreeCapability::Expand) {
                    node.capabilities.push(TreeCapability::Expand);
                }
            }

            let services_id = format!("{station_id}/services");
            self.add(make_node(
                services_id.clone(),
                Some(station_id),
                TreeNodeKind::StationServicesFolder,
                "Services".into(),
                true,
                services.revision,
                project.revision,
                ConfigState::Structural,
            ));

            if !services.histories.is_empty() {
                let histories_id = format!("{services_id}/histories");
                self.add(make_node(
                    histories_id.clone(),
                    Some(services_id.clone()),
                    TreeNodeKind::HistoryServicesFolder,
                    "History".into(),
                    true,
                    services.revision,
                    project.revision,
                    ConfigState::Structural,
                ));
                for history in &services.histories {
                    self.add(make_node(
                        format!("{histories_id}/history/{}", history.id),
                        Some(histories_id.clone()),
                        TreeNodeKind::HistoryConfig,
                        history.name.clone(),
                        false,
                        history.revision,
                        project.revision,
                        ConfigState::Configured,
                    ));
                }
            }

            if !services.schedules.is_empty() {
                let schedules_id = format!("{services_id}/schedules");
                self.add(make_node(
                    schedules_id.clone(),
                    Some(services_id.clone()),
                    TreeNodeKind::ScheduleServicesFolder,
                    "Schedules".into(),
                    true,
                    services.revision,
                    project.revision,
                    ConfigState::Structural,
                ));
                for schedule in &services.schedules {
                    self.add(make_node(
                        format!("{schedules_id}/schedule/{}", schedule.id),
                        Some(schedules_id.clone()),
                        TreeNodeKind::ScheduleConfig,
                        schedule.name.clone(),
                        false,
                        schedule.revision,
                        project.revision,
                        ConfigState::Configured,
                    ));
                }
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
            | TreeNodeKind::BacnetNetwork
            | TreeNodeKind::ModbusNetwork
            | TreeNodeKind::SnmpNetwork
            | TreeNodeKind::KnxNetwork
            | TreeNodeKind::ModbusAsyncNetwork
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
        niagara_component_type_id: None,
        niagara_component_type_ids: Vec::new(),
        niagara_extensions: Vec::new(),
        avic_manager_ids: Vec::new(),
        avic_manager_operations: Vec::new(),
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

fn attach_niagara_extensions(node: &mut TreeNode, component_type_id: &str) {
    let registry = crate::niagara_agent_registry::NiagaraAgentRegistry::embedded()
        .expect("embedded Niagara agent catalog must validate");
    if node.niagara_component_type_id.is_none() {
        node.niagara_component_type_id = Some(component_type_id.to_owned());
    }
    if !node
        .niagara_component_type_ids
        .iter()
        .any(|id| id == component_type_id)
    {
        node.niagara_component_type_ids
            .push(component_type_id.to_owned());
    }
    let avic_registry = crate::niagara_manager_contract::ProtocolManagerRegistry::embedded()
        .expect("embedded AVIC protocol manager catalog must validate");
    for manager in avic_registry.managers_for_target(component_type_id) {
        if !node
            .avic_manager_ids
            .iter()
            .any(|id| id == manager.avic_manager_id)
        {
            node.avic_manager_ids
                .push(manager.avic_manager_id.to_owned());
        }
    }
    for operation in avic_registry.operation_names_for_target(component_type_id) {
        if !node
            .avic_manager_operations
            .iter()
            .any(|existing| existing == operation)
        {
            node.avic_manager_operations.push(operation.to_owned());
        }
    }
    let additions: Vec<crate::tree_api::NiagaraTreeExtension> = registry
        .candidates_for_target(component_type_id)
        .into_iter()
        .map(|candidate| crate::tree_api::NiagaraTreeExtension {
            stable_id: candidate.binding.stable_id(candidate.module_id),
            module_id: candidate.module_id.to_owned(),
            module_version: candidate.module_version.map(str::to_owned),
            manager_name: candidate.binding.name.clone(),
            class_name: candidate.binding.class_name.clone(),
            required_permissions: candidate.binding.required_permissions.clone(),
            source_path: candidate.source_path.map(str::to_owned),
            source_blob_sha: candidate.source_blob_sha.map(str::to_owned),
        })
        .collect();
    for extension in additions {
        if !node
            .niagara_extensions
            .iter()
            .any(|existing| existing.stable_id == extension.stable_id)
        {
            node.niagara_extensions.push(extension);
        }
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

fn build_index_with_web_applications_and_protocol_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
) -> Result<TreeIndex, TreeError> {
    let mut index =
        build_index_with_web_applications(project, station_documents, web_applications)?;
    index.add_modbus_profiles(project, station_documents, modbus_profiles)?;
    index.add_snmp_profiles(project, station_documents, snmp_profiles)?;
    index.finish();
    Ok(index)
}

fn build_index_with_web_applications(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
) -> Result<TreeIndex, TreeError> {
    let mut index = build_index(project, station_documents)?;
    let mut seen_stations = BTreeSet::new();

    for (document, context) in web_applications {
        document
            .validate(context)
            .map_err(|error| TreeError::InvalidWebApplication(format!("{error:?}")))?;
        if document.station_id != context.station_id {
            return Err(TreeError::InvalidWebApplication(
                "document/context station mismatch".into(),
            ));
        }
        if !seen_stations.insert(document.station_id.as_str()) {
            return Err(TreeError::DuplicateWebApplication(
                document.station_id.clone(),
            ));
        }

        let station_node = index
            .nodes
            .values()
            .find(|node| {
                node.kind == TreeNodeKind::Station
                    && node
                        .node_id
                        .ends_with(&format!("/station/{}", document.station_id))
            })
            .cloned()
            .ok_or_else(|| TreeError::UnknownWebApplicationStation(document.station_id.clone()))?;

        let graphics_id = format!("{}/graphics", station_node.node_id);
        index.add(make_node(
            graphics_id.clone(),
            Some(station_node.node_id.clone()),
            TreeNodeKind::GraphicsFolder,
            "Graphics".into(),
            !document.nodes.is_empty(),
            document.revision,
            project.revision,
            ConfigState::Structural,
        ));

        let ids: BTreeMap<&str, String> = document
            .nodes
            .iter()
            .map(|node| {
                let segment = match node.kind {
                    WebPageNodeKind::Site => "site",
                    WebPageNodeKind::Folder => "folder",
                    WebPageNodeKind::Page => "page",
                };
                (
                    node.id.as_str(),
                    format!("{graphics_id}/{segment}/{}", node.id),
                )
            })
            .collect();

        for node in &document.nodes {
            let id = ids[node.id.as_str()].clone();
            let parent_id = match &node.parent_id {
                Some(parent) => ids.get(parent.as_str()).cloned(),
                None => Some(graphics_id.clone()),
            }
            .ok_or_else(|| {
                TreeError::InvalidWebApplication(format!("missing parent for {}", node.id))
            })?;
            let has_children = document
                .nodes
                .iter()
                .any(|child| child.parent_id.as_deref() == Some(node.id.as_str()));
            let (kind, state) = match node.kind {
                WebPageNodeKind::Site => (TreeNodeKind::WebSite, ConfigState::Configured),
                WebPageNodeKind::Folder => (TreeNodeKind::WebFolder, ConfigState::Structural),
                WebPageNodeKind::Page => (TreeNodeKind::WebPage, ConfigState::Configured),
            };

            index.add(make_node(
                id,
                Some(parent_id),
                kind,
                node.name.clone(),
                has_children,
                node.revision,
                project.revision,
                state,
            ));
        }
    }

    index.finish();
    Ok(index)
}

/// Return paged children including persisted Graphics and Modbus profile resources.
pub fn children_with_station_web_applications_and_modbus_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    query: &TreeQuery,
) -> Result<TreePage, TreeError> {
    if query.limit == 0 || query.limit > MAX_PAGE_SIZE {
        return Err(TreeError::InvalidPageSize);
    }
    let index = build_index_with_web_applications_and_modbus_profiles(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
    )?;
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

fn build_index_with_web_applications_protocol_profiles_and_station_services(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
    station_services: &[StationServicesDocument],
) -> Result<TreeIndex, TreeError> {
    let mut index = build_index_with_web_applications_and_protocol_profiles(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
        snmp_profiles,
    )?;
    index.add_station_services(project, station_documents, station_services)?;
    index.finish();
    Ok(index)
}

/// Return paged children including Station pages and typed Modbus/SNMP resources.
pub fn children_with_station_web_applications_and_protocol_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
    query: &TreeQuery,
) -> Result<TreePage, TreeError> {
    if query.limit == 0 || query.limit > MAX_PAGE_SIZE {
        return Err(TreeError::InvalidPageSize);
    }
    let index = build_index_with_web_applications_and_protocol_profiles(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
        snmp_profiles,
    )?;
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

/// Search Station pages and typed Modbus/SNMP resources.
pub fn search_with_station_web_applications_and_protocol_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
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
    let index = build_index_with_web_applications_and_protocol_profiles(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
        snmp_profiles,
    )?;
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

/// Return root-first breadcrumbs for Station pages and typed Modbus/SNMP resources.
pub fn breadcrumbs_with_station_web_applications_and_protocol_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
    node_id: &str,
) -> Result<Vec<TreeNode>, TreeError> {
    let index = build_index_with_web_applications_and_protocol_profiles(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
        snmp_profiles,
    )?;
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

/// Return paged children including persisted protocol profiles and Station services.
pub fn children_with_station_web_applications_protocol_profiles_and_services(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
    station_services: &[StationServicesDocument],
    query: &TreeQuery,
) -> Result<TreePage, TreeError> {
    if query.limit == 0 || query.limit > MAX_PAGE_SIZE {
        return Err(TreeError::InvalidPageSize);
    }
    let index = build_index_with_web_applications_protocol_profiles_and_station_services(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
        snmp_profiles,
        station_services,
    )?;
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

/// Search persisted protocol profiles and Station services in the unified tree.
#[allow(clippy::too_many_arguments)]
pub fn search_with_station_web_applications_protocol_profiles_and_services(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
    station_services: &[StationServicesDocument],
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
    let index = build_index_with_web_applications_protocol_profiles_and_station_services(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
        snmp_profiles,
        station_services,
    )?;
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

/// Return root-first breadcrumbs for protocol profiles and Station services.
pub fn breadcrumbs_with_station_web_applications_protocol_profiles_and_services(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    snmp_profiles: &[SnmpDriverProfileDocument],
    station_services: &[StationServicesDocument],
    node_id: &str,
) -> Result<Vec<TreeNode>, TreeError> {
    let index = build_index_with_web_applications_protocol_profiles_and_station_services(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
        snmp_profiles,
        station_services,
    )?;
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

/// Return paged children including persisted Graphics/Site/Folder/Page resources.
pub fn children_with_station_and_web_applications(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    query: &TreeQuery,
) -> Result<TreePage, TreeError> {
    if query.limit == 0 || query.limit > MAX_PAGE_SIZE {
        return Err(TreeError::InvalidPageSize);
    }
    let index = build_index_with_web_applications(project, station_documents, web_applications)?;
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

/// Search canonical Station and Web Application resources in one tree index.
pub fn search_with_station_and_web_applications(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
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

    let index = build_index_with_web_applications(project, station_documents, web_applications)?;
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

/// Return root-first breadcrumbs for a page in the unified Station tree.
pub fn breadcrumbs_with_station_and_web_applications(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    node_id: &str,
) -> Result<Vec<TreeNode>, TreeError> {
    let index = build_index_with_web_applications(project, station_documents, web_applications)?;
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

/// Search Project, Station, Web Application and typed Modbus profile resources.
pub fn search_with_station_web_applications_and_modbus_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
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
    let index = build_index_with_web_applications_and_modbus_profiles(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
    )?;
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

/// Return root-first breadcrumbs including typed Modbus profile resources.
pub fn breadcrumbs_with_station_web_applications_and_modbus_profiles(
    project: &SystemProject,
    station_documents: &[StationDomainDocument],
    web_applications: &[(WebApplicationDocument, PageValidationContext)],
    modbus_profiles: &[ModbusDriverProfileDocument],
    node_id: &str,
) -> Result<Vec<TreeNode>, TreeError> {
    let index = build_index_with_web_applications_and_modbus_profiles(
        project,
        station_documents,
        web_applications,
        modbus_profiles,
    )?;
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
        modbus_mapping_contract::RegisterSpace,
        modbus_profile_contract::{
            ModbusDriverProfile, ModbusDriverProfileDocument, ModbusRegisterRange,
            MODBUS_PROFILE_SCHEMA_VERSION,
        },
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
                        devices: vec![Device {
                            id: "device-a".into(),
                            name: "AHU Controller".into(),
                            revision: 1,
                            protocol_address: "device:1001".into(),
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
                    },
                ],
            }],
            discovery_inbox: vec![DiscoveryObservation {
                id: "observation-a".into(),
                source_driver_id: "driver-a".into(),
                protocol: ProtocolId("bacnet".into()),
                protocol_address: "device:2002".into(),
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

    fn web_application_fixture() -> (WebApplicationDocument, PageValidationContext) {
        let context = PageValidationContext {
            station_id: "station-a".into(),
            point_ids: BTreeSet::new(),
            graphic_document_ids: BTreeSet::new(),
            asset_ids: BTreeSet::new(),
        };
        let document = WebApplicationDocument {
            schema_version: crate::web_application::WEB_APPLICATION_SCHEMA_VERSION,
            station_id: "station-a".into(),
            revision: 4,
            nodes: vec![
                crate::web_application::WebPageNode {
                    id: "operator-site".into(),
                    station_id: "station-a".into(),
                    parent_id: None,
                    kind: WebPageNodeKind::Site,
                    name: "Operator Site".into(),
                    slug: None,
                    revision: 1,
                    page: None,
                },
                crate::web_application::WebPageNode {
                    id: "ahu-page".into(),
                    station_id: "station-a".into(),
                    parent_id: Some("operator-site".into()),
                    kind: WebPageNodeKind::Page,
                    name: "AHU Overview".into(),
                    slug: Some("ahu-overview".into()),
                    revision: 2,
                    page: Some(crate::web_application::PageDocument {
                        title: "AHU Overview".into(),
                        width: 1280,
                        height: 720,
                        elements: vec![],
                        graphic_document_ids: vec![],
                    }),
                },
            ],
        };
        (document, context)
    }

    fn modbus_station_fixture() -> StationDomainDocument {
        let mut station = station_fixture();
        station.driver_catalog[0].id = "modbus".into();
        station.driver_catalog[0].protocol = ProtocolId("modbus".into());
        station.driver_catalog[0].supported_transports = vec![TransportKind::Ip];
        station.stations[0].networks[0].drivers[0].manifest_id = "modbus".into();
        station.discovery_inbox.clear();
        station
    }

    #[test]
    fn persisted_station_history_and_schedule_config_project_under_station_services() {
        let project = project_fixture();
        let station = station_fixture();
        let services = StationServicesDocument {
            schema_version: crate::station_service_model::STATION_SERVICES_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "scada-a".into(),
            station_id: "station-a".into(),
            revision: 2,
            histories: vec![crate::station_service_model::HistoryConfig {
                id: "supply-air-history".into(),
                name: "Supply Air History".into(),
                revision: 1,
                source_point_id: "physical-temp".into(),
                enabled: true,
                sampling: crate::station_service_model::HistorySampling::Periodic {
                    interval_ms: 60_000,
                },
                retention: crate::station_service_model::HistoryRetention::Forever,
            }],
            schedules: vec![crate::station_service_model::ScheduleConfig {
                id: "occupied-schedule".into(),
                name: "Occupied Schedule".into(),
                revision: 1,
                timezone: "Etc/UTC".into(),
                enabled: true,
                target_point_ids: vec!["virtual-mode".into()],
                weekly_periods: vec![crate::station_service_model::WeeklyPeriod {
                    days: vec![0],
                    start_minute: 0,
                    end_minute: 60,
                    value: crate::station_service_model::ScheduleValue::Bool(true),
                }],
            }],
        };
        let station_node = "application/scada-a/station/station-a";
        let services_id = format!("{station_node}/services");
        let page = children_with_station_web_applications_protocol_profiles_and_services(
            &project,
            std::slice::from_ref(&station),
            &[],
            &[],
            &[],
            std::slice::from_ref(&services),
            &TreeQuery {
                parent_id: station_node.into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(page.nodes.iter().any(|node| {
            node.node_id == services_id && node.kind == TreeNodeKind::StationServicesFolder
        }));

        let service_children =
            children_with_station_web_applications_protocol_profiles_and_services(
                &project,
                std::slice::from_ref(&station),
                &[],
                &[],
                &[],
                std::slice::from_ref(&services),
                &TreeQuery {
                    parent_id: services_id.clone(),
                    offset: 0,
                    limit: 50,
                },
            )
            .unwrap();
        assert!(service_children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::HistoryServicesFolder));
        assert!(service_children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::ScheduleServicesFolder));

        let history_path = format!("{services_id}/histories/history/supply-air-history");
        let schedule_path = format!("{services_id}/schedules/schedule/occupied-schedule");
        let history = children_with_station_web_applications_protocol_profiles_and_services(
            &project,
            std::slice::from_ref(&station),
            &[],
            &[],
            &[],
            std::slice::from_ref(&services),
            &TreeQuery {
                parent_id: format!("{services_id}/histories"),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(history.nodes.iter().any(|node| node.node_id == history_path
            && node.kind == TreeNodeKind::HistoryConfig
            && node.display_name == "Supply Air History"));
        let schedule = children_with_station_web_applications_protocol_profiles_and_services(
            &project,
            &[station],
            &[],
            &[],
            &[],
            std::slice::from_ref(&services),
            &TreeQuery {
                parent_id: format!("{services_id}/schedules"),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(schedule
            .nodes
            .iter()
            .any(|node| node.node_id == schedule_path
                && node.kind == TreeNodeKind::ScheduleConfig
                && node.display_name == "Occupied Schedule"));
    }

    #[test]
    fn persisted_modbus_async_profile_projects_network_and_device_folder() {
        let project = project_fixture();
        let station = modbus_station_fixture();
        let profile = ModbusDriverProfileDocument {
            schema_version: MODBUS_PROFILE_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "scada-a".into(),
            station_id: "station-a".into(),
            driver_id: "driver-a".into(),
            driver_revision: 1,
            revision: 2,
            profile: ModbusDriverProfile::Async,
        };
        let driver_id =
            "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a";
        let network_nodes = children_with_station_web_applications_and_modbus_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: "application/scada-a/station/station-a/networks".into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(network_nodes
            .nodes
            .iter()
            .any(|node| node.node_id == driver_id && node.kind == TreeNodeKind::ModbusNetwork));

        let profile_id = format!("{driver_id}/modbus-profile");
        let profile_children = children_with_station_web_applications_and_modbus_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: profile_id,
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(profile_children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::ModbusAsyncNetwork));

        let async_network = profile_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::ModbusAsyncNetwork)
            .unwrap();
        assert_eq!(
            async_network.avic_manager_ids,
            vec!["avic.modbus-async.device-manager"]
        );
        let network_children = children_with_station_web_applications_and_modbus_profiles(
            &project,
            &[station],
            &[],
            &[profile],
            &TreeQuery {
                parent_id: async_network.node_id.clone(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let async_devices = network_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::ModbusAsyncDeviceFolder)
            .unwrap();
        assert_eq!(
            async_devices.avic_manager_ids,
            vec!["avic.modbus-async.device-manager"]
        );
    }

    #[test]
    fn persisted_modbus_server_ranges_are_projected_under_the_driver() {
        let project = project_fixture();
        let mut station = station_fixture();
        station.driver_catalog[0].id = "modbus".into();
        station.driver_catalog[0].protocol = ProtocolId("modbus".into());
        station.driver_catalog[0].supported_transports = vec![TransportKind::Ip];
        station.stations[0].networks[0].drivers[0].manifest_id = "modbus".into();
        station.discovery_inbox.clear();
        let profile = ModbusDriverProfileDocument {
            schema_version: MODBUS_PROFILE_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "scada-a".into(),
            station_id: "station-a".into(),
            driver_id: "driver-a".into(),
            driver_revision: 1,
            revision: 5,
            profile: ModbusDriverProfile::Server {
                register_ranges: vec![ModbusRegisterRange {
                    id: "holding-main".into(),
                    name: "Holding registers".into(),
                    unit_id: 1,
                    space: RegisterSpace::HoldingRegister,
                    start_address: 0,
                    count: 10,
                    point_ids: vec!["physical-temp".into()],
                }],
            },
        };
        let driver_id =
            "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a";

        let children = children_with_station_web_applications_and_modbus_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: driver_id.into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(children.nodes.iter().any(|node| {
            node.kind == TreeNodeKind::ModbusProfile
                && node.display_name == "Modbus Server"
                && node.has_children
        }));
        let device = children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Device)
            .unwrap();
        assert!(device
            .avic_manager_ids
            .contains(&"avic.modbus.point-manager".to_owned()));
        let device_children = children_with_station_web_applications_and_modbus_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: device.node_id.clone(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let points_folder = device_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::PointsFolder)
            .unwrap();
        assert!(points_folder
            .avic_manager_ids
            .contains(&"avic.modbus.point-manager".to_owned()));
        let point_children = children_with_station_web_applications_and_modbus_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: points_folder.node_id.clone(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(point_children
            .nodes
            .iter()
            .any(|node| node.node_id.ends_with("/physical-temp")));
        let profile_node_id = format!("{driver_id}/modbus-profile");
        let profile_children = children_with_station_web_applications_and_modbus_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: profile_node_id.clone(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(profile_children.nodes.iter().any(|node| {
            node.kind == TreeNodeKind::ModbusRegisterRangesFolder
                && node.display_name == "Register Ranges"
        }));
        let folder_id = format!("{profile_node_id}/register-ranges");
        let ranges = children_with_station_web_applications_and_modbus_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: folder_id,
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert_eq!(ranges.nodes.len(), 1);
        assert_eq!(ranges.nodes[0].kind, TreeNodeKind::ModbusRegisterRange);
        assert!(ranges.nodes[0].display_name.contains("Holding registers"));
        let breadcrumbs = breadcrumbs_with_station_web_applications_and_modbus_profiles(
            &project,
            &[modbus_station_fixture()],
            &[],
            &[profile],
            &ranges.nodes[0].node_id,
        )
        .unwrap();
        assert_eq!(
            breadcrumbs.last().unwrap().kind,
            TreeNodeKind::ModbusRegisterRange
        );
    }

    #[test]
    fn bacnet_devices_are_projected_under_protocol_network_and_device_folder() {
        let project = project_fixture();
        let station = station_fixture();
        let driver_id =
            "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a";
        let children = children_with_station_and_web_applications(
            &project,
            std::slice::from_ref(&station),
            &[],
            &TreeQuery {
                parent_id: "application/scada-a/station/station-a/networks".into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(children.nodes.iter().any(|node| {
            node.kind == TreeNodeKind::BacnetNetwork
                && node.node_id == driver_id
                && node.parent_id.as_deref()
                    == Some("application/scada-a/station/station-a/networks")
        }));
        let network = children
            .nodes
            .iter()
            .find(|node| node.node_id == driver_id)
            .unwrap();
        let network_managers: BTreeSet<&str> = network
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect();
        assert_eq!(
            network.niagara_component_type_id.as_deref(),
            Some("bacnet:BacnetNetwork")
        );
        assert!(network_managers.contains("BacnetDeviceManager"));
        assert_eq!(network.avic_manager_ids, vec!["avic.bacnet.device-manager"]);
        assert_eq!(network.avic_manager_operations, vec!["discover"]);
        assert!(network_managers.contains("BacnetDeviceUxManager"));
        assert!(network.niagara_extensions.iter().all(|extension| {
            extension.source_path.as_deref()
                == Some("docs/niagara-workbench/source-descriptors/bacnet-wb.xml")
                || extension.source_path.as_deref()
                    == Some("docs/niagara-workbench/source-descriptors/bacnet-ux.xml")
        }));
        let folder_nodes = children_with_station_and_web_applications(
            &project,
            std::slice::from_ref(&station),
            &[],
            &TreeQuery {
                parent_id: driver_id.into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let folder = folder_nodes.nodes.first().unwrap();
        let folder_managers: BTreeSet<&str> = folder
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect();
        assert_eq!(
            folder.niagara_component_type_id.as_deref(),
            Some("bacnet:BacnetDeviceFolder")
        );
        assert!(folder_managers.contains("BacnetDeviceManager"));
        assert!(folder_managers.contains("BacnetDeviceUxManager"));
        assert!(folder_managers.contains("BacnetConfigManager"));
        assert!(folder
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetConfigFolder".to_owned()));
        assert!(folder.niagara_extensions.iter().all(|extension| {
            matches!(extension.required_permissions.as_deref(), Some("W") | None)
        }));

        let device_folder = format!("{driver_id}/devices");
        let devices = children_with_station_and_web_applications(
            &project,
            std::slice::from_ref(&station),
            &[],
            &TreeQuery {
                parent_id: device_folder,
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(devices
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::Device));
        let device = devices
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Device)
            .unwrap();
        let device_managers: BTreeSet<&str> = device
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect();
        assert_eq!(
            device.niagara_component_type_id.as_deref(),
            Some("bacnet:BacnetPointDeviceExt")
        );
        assert!(device_managers.contains("BacnetPointManager"));
        assert!(device
            .avic_manager_ids
            .contains(&"avic.bacnet.point-manager".to_owned()));
        assert!(device_managers.contains("BacnetPointUxManager"));
        assert!(device_managers.contains("BacnetConfigManager"));
        assert!(device
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetConfigDeviceExt".to_owned()));

        let point_folder_page = children_with_station_and_web_applications(
            &project,
            std::slice::from_ref(&station),
            &[],
            &TreeQuery {
                parent_id: device.node_id.clone(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let point_folder = point_folder_page
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::PointsFolder)
            .unwrap();
        assert_eq!(
            point_folder.niagara_component_type_id.as_deref(),
            Some("bacnet:BacnetPointFolder")
        );
        let folder_managers: BTreeSet<&str> = point_folder
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect();
        assert!(folder_managers.contains("BacnetPointManager"));
        assert!(point_folder
            .avic_manager_ids
            .contains(&"avic.bacnet.point-manager".to_owned()));
        assert!(folder_managers.contains("BacnetPointUxManager"));
        assert!(point_folder
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetPointFolder".to_owned()));

        let points = children_with_station_and_web_applications(
            &project,
            std::slice::from_ref(&station),
            &[],
            &TreeQuery {
                parent_id: point_folder.node_id.clone(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let point = points
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Point)
            .unwrap();
        assert!(point.niagara_component_type_id.is_none());
        assert!(point.niagara_extensions.is_empty());
    }

    #[test]
    fn persisted_snmp_profile_projects_manager_families_under_profile() {
        let project = project_fixture();
        let mut station = station_fixture();
        station.driver_catalog[0].id = "snmp".into();
        station.driver_catalog[0].protocol = ProtocolId("snmp".into());
        station.driver_catalog[0].supported_transports = vec![TransportKind::Ip];
        station.stations[0].networks[0].drivers[0].manifest_id = "snmp".into();
        station.discovery_inbox.clear();

        let profile = SnmpDriverProfileDocument {
            schema_version: crate::snmp_profile_contract::SNMP_PROFILE_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "scada-a".into(),
            station_id: "station-a".into(),
            driver_id: "driver-a".into(),
            driver_revision: 1,
            revision: 2,
            targets: vec![crate::snmp_profile_contract::SnmpTarget {
                id: "target-a".into(),
                name: "SNMP Router".into(),
                host: "192.0.2.1".into(),
                port: 161,
                version: crate::snmp_profile_contract::SnmpVersion::V2c,
                timeout_ms: 1_000,
                retries: 1,
                community_secret: Some(crate::snmp_profile_contract::SnmpCredentialReference {
                    secret_ref: "secret-community".into(),
                }),
                v3_user: None,
                v3_security_level: None,
                v3_auth_secret: None,
                v3_priv_secret: None,
            }],
            point_bindings: vec![],
            tables: vec![],
            trap: crate::snmp_profile_contract::SnmpTrapProfile {
                enabled: false,
                listen_address: "0.0.0.0".into(),
                listen_port: 162,
                source_device_ids: vec![],
            },
            export: crate::snmp_profile_contract::SnmpExportProfile {
                enabled: false,
                export_table_ids: vec![],
            },
        };
        let driver_id =
            "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a";
        let network_root = children_with_station_web_applications_and_protocol_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: "application/scada-a/station/station-a/networks".into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(network_root
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::SnmpNetwork));
        let snmp_network = network_root
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::SnmpNetwork)
            .unwrap();
        assert_eq!(
            snmp_network.avic_manager_ids,
            vec!["avic.snmp.device-manager"]
        );
        let network_children = children_with_station_web_applications_and_protocol_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: driver_id.into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(network_children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::SnmpDeviceFolder));
        let snmp_folder = network_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::SnmpDeviceFolder)
            .unwrap();
        assert_eq!(
            snmp_folder.avic_manager_ids,
            vec!["avic.snmp.device-manager"]
        );
        let device_folder_id = format!("{driver_id}/devices");
        let target_nodes = children_with_station_web_applications_and_protocol_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: device_folder_id.clone(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let snmp_target = target_nodes
            .nodes
            .iter()
            .find(|node| {
                node.kind == TreeNodeKind::SnmpDevice
                    && node.node_id == format!("{device_folder_id}/target/target-a")
                    && node.parent_id.as_deref() == Some(device_folder_id.as_str())
            })
            .unwrap();
        for expected_manager in [
            "avic.snmp.point-manager",
            "avic.snmp.object-manager",
            "avic.snmp.trap-manager",
        ] {
            assert!(
                snmp_target
                    .avic_manager_ids
                    .iter()
                    .any(|id| id == expected_manager),
                "{expected_manager}"
            );
        }
        assert!(snmp_target
            .niagara_component_type_ids
            .contains(&"snmp:SnmpPointDeviceExt".to_owned()));

        let profile_id = format!("{driver_id}/snmp-profile");
        let profile_children = children_with_station_web_applications_and_protocol_profiles(
            &project,
            std::slice::from_ref(&station),
            &[],
            &[],
            std::slice::from_ref(&profile),
            &TreeQuery {
                parent_id: profile_id,
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let points_folder = profile_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::SnmpPointsFolder)
            .unwrap();
        assert!(points_folder
            .avic_manager_ids
            .contains(&"avic.snmp.point-manager".to_owned()));
        assert!(points_folder
            .niagara_component_type_ids
            .contains(&"snmp:SnmpPointFolder".to_owned()));

        let trap = profile_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::SnmpTrapProfile)
            .unwrap();
        assert!(trap
            .avic_manager_ids
            .contains(&"avic.snmp.trap-manager".to_owned()));

        let export = profile_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::SnmpExportProfile)
            .unwrap();
        assert!(export
            .avic_manager_ids
            .contains(&"avic.snmp.export-manager".to_owned()));

        assert!(profile_children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::SnmpTablesFolder));
    }

    #[test]
    fn knx_network_and_device_folder_resolve_native_rust_manager() {
        let project = project_fixture();
        let mut station = station_fixture();
        station.driver_catalog[0].id = "knx".into();
        station.driver_catalog[0].protocol = ProtocolId("knx".into());
        station.driver_catalog[0].supported_transports = vec![TransportKind::Ip];
        station.stations[0].networks[0].drivers[0].manifest_id = "knx".into();
        station.discovery_inbox.clear();

        let driver_id =
            "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a";
        let networks = children_with_station_and_web_applications(
            &project,
            std::slice::from_ref(&station),
            &[],
            &TreeQuery {
                parent_id: "application/scada-a/station/station-a/networks".into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let network = networks
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::KnxNetwork)
            .unwrap();
        assert_eq!(network.node_id, driver_id);
        assert_eq!(network.avic_manager_ids, vec!["avic.knx.device-manager"]);

        let folders = children_with_station_and_web_applications(
            &project,
            std::slice::from_ref(&station),
            &[],
            &TreeQuery {
                parent_id: driver_id.into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        let folder = folders
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::KnxDeviceFolder)
            .unwrap();
        assert_eq!(folder.avic_manager_ids, vec!["avic.knx.device-manager"]);
    }

    #[test]
    fn persisted_web_pages_are_projected_under_station_graphics() {
        let project = project_fixture();
        let station = station_fixture();
        let (web, context) = web_application_fixture();
        let station_id = "application/scada-a/station/station-a";

        let children = children_with_station_and_web_applications(
            &project,
            &[station],
            &[(web, context)],
            &TreeQuery {
                parent_id: station_id.into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(children
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::GraphicsFolder));

        let graphics_id = format!("{station_id}/graphics");
        let graphics = children_with_station_and_web_applications(
            &project,
            &[station_fixture()],
            &[web_application_fixture()],
            &TreeQuery {
                parent_id: graphics_id,
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert_eq!(graphics.nodes.len(), 1);
        assert_eq!(graphics.nodes[0].kind, TreeNodeKind::WebSite);

        let site_id = graphics.nodes[0].node_id.clone();
        let site = children_with_station_and_web_applications(
            &project,
            &[station_fixture()],
            &[web_application_fixture()],
            &TreeQuery {
                parent_id: site_id,
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert_eq!(site.nodes.len(), 1);
        assert_eq!(site.nodes[0].kind, TreeNodeKind::WebPage);
        assert_eq!(site.nodes[0].display_name, "AHU Overview");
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
                    parent_id: format!("{driver_id}/devices"),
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
        assert_eq!(device_points.nodes.len(), 1);
        let points_folder = &device_points.nodes[0];
        assert_eq!(points_folder.kind, TreeNodeKind::PointsFolder);
        assert_eq!(points_folder.node_id, format!("{device_id}/points"));

        let physical_points = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: points_folder.node_id.clone(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert_eq!(physical_points.nodes.len(), 1);
        assert_eq!(
            physical_points.nodes[0].node_id,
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
