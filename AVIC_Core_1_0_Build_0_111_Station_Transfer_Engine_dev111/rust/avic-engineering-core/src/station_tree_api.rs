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
    validate_station_document, BacnetCalendarOrigin, BacnetScheduleOrigin, Device,
    DiscoveryObservation, DriverInstance, Network, Point, PointOwner, Station,
    StationDomainDocument, StationModelError,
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
    /// Visible Navigator parent; generic Network remains hidden for BACnet.
    parent: &'a str,
    /// Canonical identity scope retained even when the Network node is hidden.
    identity_parent: &'a str,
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
        let has_non_bacnet_driver = network.drivers.iter().any(|driver| {
            !document.driver_catalog.iter().any(|manifest| {
                manifest.id == driver.manifest_id
                    && manifest.version == driver.manifest_version
                    && manifest.protocol.0 == "bacnet"
            })
        });
        // Niagara exposes BACnetNetwork directly under Station → Networks.
        // The generic Network remains an internal transport/configuration scope
        // and stays embedded in stable IDs, not as an extra Navigator node.
        if has_non_bacnet_driver {
            self.add(make_node(
                network_id.clone(),
                Some(parent.into()),
                TreeNodeKind::Network,
                network.name.clone(),
                true,
                network.revision,
                project.revision,
                ConfigState::Configured,
            ));
        }
        for driver in &network.drivers {
            let is_bacnet = document.driver_catalog.iter().any(|manifest| {
                manifest.id == driver.manifest_id
                    && manifest.version == driver.manifest_version
                    && manifest.protocol.0 == "bacnet"
            });
            self.add_driver(
                DriverTreeContext {
                    project,
                    app,
                    document,
                    station,
                    network,
                    parent: if is_bacnet { parent } else { &network_id },
                    identity_parent: &network_id,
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
            identity_parent,
        } = context;
        let driver_id = format!("{identity_parent}/driver/{}", driver.id);
        let has_points = station.points.iter().any(|point| {
            matches!(
                &point.owner,
                PointOwner::Physical { driver_id: owner_driver, .. } if owner_driver == &driver.id
            )
        });
        let is_bacnet_driver = document.driver_catalog.iter().any(|manifest| {
            manifest.id == driver.manifest_id
                && manifest.version == driver.manifest_version
                && manifest.protocol.0 == "bacnet"
        });
        let mut driver_node = make_node(
            driver_id.clone(),
            Some(parent.into()),
            if is_bacnet_driver {
                TreeNodeKind::BacnetNetwork
            } else {
                TreeNodeKind::DriverInstance
            },
            driver.name.clone(),
            !driver.devices.is_empty() || has_points || is_bacnet_driver,
            driver.revision,
            project.revision,
            ConfigState::Configured,
        );
        if is_bacnet_driver {
            attach_niagara_extensions(&mut driver_node, "bacnet:BacnetNetwork");
        }
        self.add(driver_node);

        if is_bacnet_driver {
            if !driver.bacnet_ports.is_empty() {
                let ports_folder_id = format!("{driver_id}/ports");
                self.add(make_node(
                    ports_folder_id.clone(),
                    Some(driver_id.clone()),
                    TreeNodeKind::BacnetPortsFolder,
                    "Ports".into(),
                    true,
                    driver.revision,
                    project.revision,
                    ConfigState::Structural,
                ));
                for port in &driver.bacnet_ports {
                    let transport_name = match port.transport {
                        crate::bacnet_port_contract::BacnetPortTransport::Ip => "BACnet/IP",
                        crate::bacnet_port_contract::BacnetPortTransport::Mstp => "MS/TP",
                    };
                    let operational_name = if port.enabled { "enabled" } else { "disabled" };
                    let mut port_node = make_node(
                        format!("{ports_folder_id}/{}", port.identity.port_id),
                        Some(ports_folder_id.clone()),
                        TreeNodeKind::BacnetPort,
                        format!(
                            "{transport_name} — network {} — {operational_name}",
                            port.identity.network_number
                        ),
                        false,
                        driver.revision,
                        project.revision,
                        ConfigState::Configured,
                    );
                    port_node.bacnet_port_id = Some(port.identity.port_id.clone());
                    port_node.bacnet_port_transport = Some(port.transport);
                    port_node.bacnet_port_enabled = Some(port.enabled);
                    port_node.bacnet_port_network_number = Some(port.identity.network_number);
                    self.add(port_node);
                }
            }
            for descriptor in manager_descriptors_for(BacnetManagerOwner::BacnetNetwork) {
                let (_, label) = bacnet_manager_tree_identity(descriptor.id);
                self.add(make_node(
                    format!("{driver_id}/manager/bacnet-device-manager"),
                    Some(driver_id.clone()),
                    TreeNodeKind::BacnetManager,
                    label.into(),
                    false,
                    driver.revision,
                    project.revision,
                    ConfigState::Structural,
                ));
            }
        }

        let device_parent = if is_bacnet_driver {
            let folder_id = format!("{driver_id}/devices");
            let mut folder_node = make_node(
                folder_id.clone(),
                Some(driver_id.clone()),
                TreeNodeKind::BacnetDeviceFolder,
                "Devices".into(),
                !driver.devices.is_empty(),
                driver.revision,
                project.revision,
                ConfigState::Structural,
            );
            attach_niagara_extensions(&mut folder_node, "bacnet:BacnetDeviceFolder");
            attach_niagara_extensions(&mut folder_node, "bacnet:BacnetConfigFolder");
            self.add(folder_node);
            folder_id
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
                is_bacnet_driver,
                &device_parent,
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
        if is_bacnet_driver {
            attach_niagara_extensions(&mut device_node, "bacnet:BacnetPointDeviceExt");
            attach_niagara_extensions(&mut device_node, "bacnet:BacnetConfigDeviceExt");
        }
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
        if is_bacnet_driver {
            // Niagara's BACnet Export Manager owns dynamically-created server
            // objects. Keep this manager distinct from the Log Export Manager.
            self.add(make_node(
                format!("{device_id}/manager/bacnet-export-manager"),
                Some(device_id.clone()),
                TreeNodeKind::BacnetManager,
                "Export Manager".into(),
                station
                    .bacnet_notification_classes
                    .iter()
                    .any(|item| item.driver_id == driver.id && item.device_id == device.id)
                    || station
                        .bacnet_event_enrollments
                        .iter()
                        .any(|item| item.driver_id == driver.id && item.device_id == device.id),
                device.revision,
                project.revision,
                ConfigState::Structural,
            ));
            for class in station
                .bacnet_notification_classes
                .iter()
                .filter(|item| item.driver_id == driver.id && item.device_id == device.id)
            {
                self.add(make_node(
                    format!("notification-class/{}/{}/{}", app.id, station.id, class.id),
                    Some(format!("{device_id}/manager/bacnet-export-manager")),
                    TreeNodeKind::NotificationClass,
                    class.name.clone(),
                    false,
                    class.revision,
                    project.revision,
                    ConfigState::Configured,
                ));
            }
            for enrollment in station
                .bacnet_event_enrollments
                .iter()
                .filter(|item| item.driver_id == driver.id && item.device_id == device.id)
            {
                self.add(make_node(
                    format!(
                        "event-enrollment/{}/{}/{}",
                        app.id, station.id, enrollment.id
                    ),
                    Some(format!("{device_id}/manager/bacnet-export-manager")),
                    TreeNodeKind::EventEnrollment,
                    enrollment.name.clone(),
                    false,
                    enrollment.revision,
                    project.revision,
                    ConfigState::Configured,
                ));
            }
            let has_trend_logs = station
                .bacnet_trend_logs
                .iter()
                .any(|item| item.driver_id == driver.id && item.device_id == device.id);
            self.add(make_node(
                format!("{device_id}/manager/bacnet-niagara-log-export-manager"),
                Some(device_id.clone()),
                TreeNodeKind::BacnetManager,
                "Niagara Log Export Manager".into(),
                has_trend_logs,
                device.revision,
                project.revision,
                ConfigState::Structural,
            ));
            for trend_log in station
                .bacnet_trend_logs
                .iter()
                .filter(|item| item.driver_id == driver.id && item.device_id == device.id)
            {
                self.add(make_node(
                    format!("trend-log/{}/{}/{}", app.id, station.id, trend_log.id),
                    Some(format!(
                        "{device_id}/manager/bacnet-niagara-log-export-manager"
                    )),
                    TreeNodeKind::TrendLog,
                    trend_log.name.clone(),
                    false,
                    trend_log.revision,
                    project.revision,
                    ConfigState::Configured,
                ));
            }
        }
        if is_bacnet_driver {
            for schedule in station.bacnet_schedules.iter().filter(|schedule| {
                schedule.driver_id == driver.id && schedule.device_id == device.id
            }) {
                let manager_id = match schedule.origin {
                    BacnetScheduleOrigin::DeviceImport => "bacnet-schedule-import",
                    BacnetScheduleOrigin::StationExport => "bacnet-schedule-export",
                };
                self.add(make_node(
                    format!("schedule/{}/{}/{}", app.id, station.id, schedule.id),
                    Some(format!("{device_id}/manager/{manager_id}")),
                    TreeNodeKind::Schedule,
                    schedule.name.clone(),
                    false,
                    schedule.revision,
                    project.revision,
                    ConfigState::Configured,
                ));
            }
            for calendar in station.bacnet_calendars.iter().filter(|calendar| {
                calendar.driver_id == driver.id && calendar.device_id == device.id
            }) {
                let manager_id = match calendar.origin {
                    BacnetCalendarOrigin::DeviceImport => "bacnet-schedule-import",
                    BacnetCalendarOrigin::StationExport => "bacnet-schedule-export",
                };
                self.add(make_node(
                    format!("calendar/{}/{}/{}", app.id, station.id, calendar.id),
                    Some(format!("{device_id}/manager/{manager_id}")),
                    TreeNodeKind::Calendar,
                    calendar.name.clone(),
                    false,
                    calendar.revision,
                    project.revision,
                    ConfigState::Configured,
                ));
            }
        }
        let point_parent = if is_bacnet_driver && !points.is_empty() {
            // Niagara BACnet hierarchy is Device → Points Folder → Point.
            // The folder is structural; each Point remains the canonical Station Point.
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
            attach_niagara_extensions(&mut points_folder, "bacnet:BacnetPointFolder");
            self.add(points_folder);
            points_folder_id
        } else {
            device_id.clone()
        };
        for point in points {
            self.add_point(project, app, station, point, &point_parent);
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
        let mut node = make_node(
            id,
            Some(parent.into()),
            TreeNodeKind::DiscoveryObservation,
            label,
            false,
            document_revision,
            project.revision,
            ConfigState::Structural,
        );
        node.protocol_address = Some(observation.protocol_address.clone());
        node.discovery_protocol = Some(observation.protocol.0.clone());
        node.discovery_observed_at_unix_ms = Some(observation.observed_at_unix_ms);
        node.discovery_confidence_basis_points = Some(observation.confidence_basis_points);
        node.discovery_identity_evidence = observation.identity_evidence.clone();
        self.add(node);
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
            | TreeNodeKind::DriverInstance
            | TreeNodeKind::Device
            | TreeNodeKind::Point
            | TreeNodeKind::Schedule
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
        niagara_component_type_id: None,
        niagara_component_type_ids: Vec::new(),
        niagara_extensions: Vec::new(),
        device_origin: None,
        protocol_address: None,
        discovery_protocol: None,
        discovery_observed_at_unix_ms: None,
        discovery_confidence_basis_points: None,
        discovery_identity_evidence: Vec::new(),
        bacnet_port_id: None,
        bacnet_port_transport: None,
        bacnet_port_enabled: None,
        bacnet_port_network_number: None,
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
            BacnetCalendar, BacnetSchedule, BacnetScheduleValueKind, Device, DiscoveryObservation,
            DriverInstance, DriverManifest, IdentityEvidence, Network, NetworkKind, Point,
            PointAccess, PointDirection, PointOwner, PointValueType, ProtocolId, QualitySemantics,
            ScalarType, TransportBinding, TransportKind, UnitDimension,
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
                    configuration: None,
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
                        protocol_configuration: Some(
                            crate::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                                protocol_id: "bacnet".into(),
                                transport: crate::station_model::TransportKind::Ip,
                            },
                        ),
                        bacnet_ports: vec![crate::bacnet_port_contract::BacnetNetworkPort {
                            identity: crate::bacnet_port_contract::BacnetPortIdentity {
                                network_id: "network-a".into(),
                                port_id: "ip/uplink".into(),
                                network_number: 100,
                            },
                            transport: crate::bacnet_port_contract::BacnetPortTransport::Ip,
                            enabled: true,
                            mstp: None,
                        }],
                        devices: vec![Device {
                            id: "device-a".into(),
                            name: "AHU Controller".into(),
                            revision: 1,
                            protocol_address: "device:1001".into(),
                            port_id: Some("ip/uplink".into()),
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
                interlocks: vec![],
                bacnet_schedules: vec![],
                bacnet_calendars: vec![],
                bacnet_notification_classes: vec![],
                bacnet_event_enrollments: vec![],
                bacnet_trend_logs: vec![],
            }],
            discovery_inbox: vec![DiscoveryObservation {
                id: "observation-a".into(),
                source_driver_id: "driver-a".into(),
                protocol: ProtocolId("bacnet".into()),
                protocol_address: "device:2002".into(),
                port_id: Some("ip/uplink".into()),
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
    fn bacnet_network_uses_niagara_protocol_tree_and_source_manager_bindings() {
        let project = project_fixture();
        let station = station_fixture();
        let networks_id = "application/scada-a/station/station-a/networks";
        let children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: networks_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let bacnet_network = children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::BacnetNetwork)
            .expect("Niagara exposes BACnetNetwork directly under Station/Networks");
        assert!(
            !children
                .nodes
                .iter()
                .any(|node| node.kind == TreeNodeKind::Network),
            "generic Network is transport/configuration scope, not a Niagara Navigator node for a BACnet-only network"
        );
        let network_id = "application/scada-a/station/station-a/networks/network/network-a";
        let expected_driver_id = format!("{network_id}/driver/driver-a");
        assert_eq!(bacnet_network.node_id, expected_driver_id);
        assert_eq!(bacnet_network.parent_id.as_deref(), Some(networks_id));
        assert_eq!(
            bacnet_network.niagara_component_type_id.as_deref(),
            Some("bacnet:BacnetNetwork")
        );
        assert!(bacnet_network
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetNetwork".to_owned()));
        let network_manager = bacnet_network
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect::<Vec<_>>();
        assert!(network_manager.contains(&"BacnetDeviceManager"));
        assert!(network_manager.contains(&"BacnetDeviceUxManager"));

        let network_children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: bacnet_network.node_id.clone(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let ports_folder = network_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::BacnetPortsFolder)
            .expect("Niagara BACnetNetwork must expose its link Ports folder");
        assert_eq!(ports_folder.display_name, "Ports");
        assert_eq!(
            ports_folder.parent_id.as_deref(),
            Some(expected_driver_id.as_str())
        );
        let port_children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: ports_folder.node_id.clone(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let port = port_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::BacnetPort)
            .expect("Ports folder must expose configured BACnet/IP port");
        assert_eq!(port.bacnet_port_id.as_deref(), Some("ip/uplink"));
        assert_eq!(
            port.bacnet_port_transport,
            Some(crate::bacnet_port_contract::BacnetPortTransport::Ip)
        );
        assert_eq!(port.bacnet_port_enabled, Some(true));
        assert_eq!(port.bacnet_port_network_number, Some(100));
        assert!(port.display_name.contains("BACnet/IP"));

        let manager = network_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::BacnetManager)
            .expect("AVIC manager command entry must be attached to the canonical BACnetNetwork");
        assert_eq!(
            manager.node_id,
            format!("{expected_driver_id}/manager/bacnet-device-manager")
        );
        let folder = network_children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::BacnetDeviceFolder)
            .expect("Niagara BACnetNetwork must expose its Devices folder");
        assert_eq!(folder.display_name, "Devices");
        assert_eq!(
            folder.parent_id.as_deref(),
            Some(expected_driver_id.as_str())
        );
        assert!(folder
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetDeviceFolder".to_owned()));
        assert!(folder
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetConfigFolder".to_owned()));
        let folder_managers = folder
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect::<Vec<_>>();
        assert!(folder_managers.contains(&"BacnetDeviceManager"));
        assert!(folder_managers.contains(&"BacnetConfigManager"));

        let devices = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: folder.node_id.clone(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let device = devices
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Device)
            .expect("BACnet Devices folder must contain the canonical Device");
        assert_eq!(device.protocol_address.as_deref(), Some("device:1001"));
        assert!(device
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetPointDeviceExt".to_owned()));
        assert!(device
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetConfigDeviceExt".to_owned()));
        let device_managers = device
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect::<Vec<_>>();
        assert!(device_managers.contains(&"BacnetPointManager"));
        assert!(device_managers.contains(&"BacnetPointUxManager"));
        assert!(device_managers.contains(&"BacnetConfigManager"));
    }

    #[test]
    fn imported_bacnet_schedule_is_visible_under_its_device_schedule_manager() {
        let project = project_fixture();
        let mut station = station_fixture();
        station.stations[0].bacnet_calendars.push(BacnetCalendar {
            id: "calendar-holidays".into(),
            origin: BacnetCalendarOrigin::DeviceImport,
            name: "Holiday Calendar".into(),
            revision: 3,
            driver_id: "driver-a".into(),
            device_id: "device-a".into(),
            device_instance: 1001,
            object_instance: 4,
            description: Some("Site holidays".into()),
            entries: vec![serde_json::json!({
                "value_type": "calendar_entry",
                "value": {
                    "kind": "date",
                    "value": {"year": 255, "month": 12, "day": 25, "weekday": 255}
                }
            })],
        });
        station.stations[0].bacnet_schedules.push(BacnetSchedule {
            id: "schedule-occupied".into(),
            origin: BacnetScheduleOrigin::DeviceImport,
            name: "Occupied Schedule".into(),
            revision: 2,
            driver_id: "driver-a".into(),
            device_id: "device-a".into(),
            device_instance: 1001,
            object_instance: 7,
            protocol_revision: 4,
            value_kind: BacnetScheduleValueKind::Boolean,
            schedule_default: None,
            present_value: None,
            weekly_schedule: Some(serde_json::json!({
                "value_type": "weekly_schedule",
                "value": []
            })),
            exception_count: 0,
            exception_events: vec![],
            reference_list: None,
        });
        let manager_id = "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a/devices/device/device-a/manager/bacnet-schedule-import";
        let children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: manager_id.into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        let schedule = children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Schedule)
            .expect("imported Schedule must appear under its Niagara manager");
        assert_eq!(schedule.display_name, "Occupied Schedule");
        assert_eq!(
            schedule.node_id,
            "schedule/scada-a/station-a/schedule-occupied"
        );
        assert_eq!(schedule.parent_id.as_deref(), Some(manager_id));
        assert_eq!(schedule.object_revision, 2);
        let calendar = children
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Calendar)
            .expect("imported Calendar must appear under the same Niagara Schedule Manager");
        assert_eq!(calendar.display_name, "Holiday Calendar");
        assert_eq!(
            calendar.node_id,
            "calendar/scada-a/station-a/calendar-holidays"
        );
        assert_eq!(calendar.parent_id.as_deref(), Some(manager_id));
        assert_eq!(calendar.object_revision, 3);

        let station_children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: "application/scada-a/station/station-a".into(),
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert!(
            !station_children
                .nodes
                .iter()
                .any(|node| node.kind == TreeNodeKind::SchedulesFolder),
            "Niagara schedules belong to the BACnet device Schedule Manager, not a duplicate Station folder"
        );
    }

    #[test]
    fn bacnet_device_projects_only_its_extension_managers() {
        let project = project_fixture();
        let station = station_fixture();
        let device_id = "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a/devices/device/device-a";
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
        assert_eq!(manager_names.len(), 7);
    }

    #[test]
    fn non_bacnet_device_does_not_expose_bacnet_managers() {
        let project = project_fixture();
        let mut station = station_fixture();
        station.driver_catalog[0].id = "modbus-tcp".into();
        station.driver_catalog[0].protocol = crate::station_model::ProtocolId("modbus".into());
        let driver = &mut station.stations[0].networks[0].drivers[0];
        driver.bacnet_ports.clear();
        driver.devices[0].port_id = None;
        driver.name = "Modbus TCP Driver".into();
        driver.manifest_id = "modbus-tcp".into();
        match driver.protocol_configuration.as_mut() {
            Some(crate::driver_protocol_config::DriverProtocolConfiguration::Unconfigured {
                protocol_id,
                ..
            }) => *protocol_id = "modbus".into(),
            _ => panic!("test driver must use explicit Unconfigured protocol settings"),
        }
        driver.devices[0].protocol_address = "unit:1".into();
        if let crate::station_model::PointOwner::Physical { source_binding, .. } =
            &mut station.stations[0].points[0].owner
        {
            *source_binding = "holding-register:40001".into();
        }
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
        let device_folder_id = format!("{driver_id}/devices");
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
                    parent_id: device_folder_id.clone(),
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
        let device_id = "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a/devices/device/device-a";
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
        let points_folder = device_points
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::PointsFolder)
            .expect("Niagara BACnet Device must contain a structural Points folder");
        assert_eq!(points_folder.display_name, "Points");
        assert_eq!(points_folder.parent_id.as_deref(), Some(device_id));
        assert_eq!(points_folder.config_state, ConfigState::Structural);
        assert!(points_folder
            .niagara_component_type_ids
            .contains(&"bacnet:BacnetPointFolder".to_owned()));
        let point_folder_managers = points_folder
            .niagara_extensions
            .iter()
            .map(|extension| extension.manager_name.as_str())
            .collect::<Vec<_>>();
        assert!(point_folder_managers.contains(&"BacnetPointManager"));
        assert!(point_folder_managers.contains(&"BacnetPointUxManager"));
        assert!(!device_points
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::Point));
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
        let physical_point = physical_points
            .nodes
            .iter()
            .find(|node| node.kind == TreeNodeKind::Point)
            .expect("canonical Station Point must be below BACnet Points folder");
        assert_eq!(physical_points.nodes.len(), 1);
        assert_eq!(
            physical_point.node_id,
            "point/scada-a/station-a/physical-temp"
        );
        assert_eq!(
            physical_point.parent_id.as_deref(),
            Some(points_folder.node_id.as_str())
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
    fn bacnet_server_creator_objects_are_visible_under_their_niagara_managers() {
        let project = project_fixture();
        let mut station = station_fixture();
        let owner = &mut station.stations[0];
        // EventEnrollment's Object_Property_Reference must resolve through
        // the Niagara Point Manager ProxyExt binding, not a free-form ID.
        owner.points[0].bacnet_proxy = Some(crate::station_model::BacnetProxyExt {
            device_instance: 1001,
            object_type: 0,
            object_instance: 1,
            property_id: 85,
            array_index: None,
            write_priority: 16,
        });
        owner
            .bacnet_notification_classes
            .push(crate::station_model::BacnetNotificationClass {
                id: "notification_class_7".into(),
                origin: crate::station_model::BacnetServerObjectOrigin::StationExport,
                name: "Plant Alarms".into(),
                revision: 1,
                driver_id: "driver-a".into(),
                device_id: "device-a".into(),
                device_instance: 1001,
                object_instance: 7,
                description: "Alarm class".into(),
                priorities: [1, 2, 3],
                ack_required_mask: 0b111,
                recipients: vec![],
                folder_id: None,
                descriptor: serde_json::json!({
                    "id": {"object_type": 15, "instance": 7},
                    "object_name": "Plant Alarms",
                    "description": "Alarm class",
                    "revision": 1,
                    "priorities": [1, 2, 3],
                    "ack_required_mask": 7,
                    "recipients": [],
                    "folder_id": null,
                    "component": {
                        "station_id": "station-a",
                        "component_id": "notification_class_7",
                        "generation": 1
                    }
                }),
            });
        owner
            .bacnet_event_enrollments
            .push(crate::station_model::BacnetEventEnrollment {
                id: "event_enrollment_3".into(),
                origin: crate::station_model::BacnetServerObjectOrigin::StationExport,
                name: "Supply Air High".into(),
                revision: 1,
                driver_id: "driver-a".into(),
                device_id: "device-a".into(),
                device_instance: 1001,
                object_instance: 3,
                notification_class_instance: 7,
                description: "Supply air high event".into(),
                monitored_object: crate::bacnet_server_contract::BacnetObjectId {
                    object_type: 0,
                    instance: 1,
                },
                monitored_property: crate::bacnet_server_events::BacnetEventPropertyReference {
                    property_identifier: 85,
                    array_index: None,
                },
                event_type: crate::bacnet_server_events::BacnetEventType::OutOfRange,
                event_detection_enable: true,
                event_parameters: serde_json::json!({
                    "kind": "out_of_range",
                    "low_limit": 0.0,
                    "high_limit": 40.0,
                    "deadband": 1.0
                }),
                notify_type: crate::bacnet_server_events::BacnetNotifyType::Alarm,
                event_enable_mask: 0b111,
                folder_id: None,
                descriptor: serde_json::json!({
                    "id": {"object_type": 9, "instance": 3},
                    "object_name": "Supply Air High",
                    "description": "Supply air high event",
                    "revision": 1,
                    "folder_id": null,
                    "component": {
                        "station_id": "station-a",
                        "component_id": "event_enrollment_3",
                        "generation": 1
                    },
                    "notification_class": {"object_type": 15, "instance": 7},
                    "event_enable_mask": 7,
                    "event_detection_enable": true,
                    "monitored_object": {"object_type": 0, "instance": 1},
                    "monitored_property": {"property_identifier": 85, "array_index": null},
                    "event_type": "out_of_range",
                    "event_parameters": {
                        "kind": "out_of_range",
                        "low_limit": 0.0,
                        "high_limit": 40.0,
                        "deadband": 1.0
                    },
                    "notify_type": "alarm"
                }),
            });
        owner
            .bacnet_trend_logs
            .push(crate::station_model::BacnetTrendLog {
                id: "trendLog5".into(),
                origin: crate::station_model::BacnetServerObjectOrigin::StationExport,
                name: "Supply Air History".into(),
                revision: 1,
                driver_id: "driver-a".into(),
                device_id: "device-a".into(),
                device_instance: 1001,
                object_instance: 5,
                description: "History export".into(),
                log_kind: crate::bacnet_server_resources::BacnetTrendLogKind::TrendLog,
                record_mode:
                    crate::bacnet_server_resources::BacnetHistoryRecordMode::TimestampedValue,
                histories: vec![crate::bacnet_server_resources::BacnetHistoryBinding {
                    station_id: "station-a".into(),
                    history_id: "history-a".into(),
                    generation: 1,
                }],
                buffer_size: 100,
                stop_when_full: false,
                enable: true,
                folder_id: None,
                descriptor: serde_json::json!({
                    "log_kind": "trend_log",
                    "record_mode": "timestamped_value",
                    "object_instance": 5,
                    "buffer_size": 100,
                    "stop_when_full": false,
                    "enable": true
                }),
            });

        let device_id = "application/scada-a/station/station-a/networks/network/network-a/driver/driver-a/devices/device/device-a";
        let children = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: device_id.into(),
                offset: 0,
                limit: 50,
            },
        )
        .unwrap();
        assert!(children.nodes.iter().any(|node| {
            node.node_id == format!("{device_id}/manager/bacnet-export-manager")
                && node.kind == TreeNodeKind::BacnetManager
        }));
        assert!(children.nodes.iter().any(|node| {
            node.node_id == format!("{device_id}/manager/bacnet-niagara-log-export-manager")
                && node.kind == TreeNodeKind::BacnetManager
        }));

        let export_manager = format!("{device_id}/manager/bacnet-export-manager");
        let exports = children_with_station_resources(
            &project,
            std::slice::from_ref(&station),
            &TreeQuery {
                parent_id: export_manager,
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert!(exports
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::NotificationClass));
        assert!(exports
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::EventEnrollment));

        let log_manager = format!("{device_id}/manager/bacnet-niagara-log-export-manager");
        let logs = children_with_station_resources(
            &project,
            &[station],
            &TreeQuery {
                parent_id: log_manager,
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
        assert!(logs
            .nodes
            .iter()
            .any(|node| node.kind == TreeNodeKind::TrendLog));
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
        assert_eq!(
            items.nodes[0].protocol_address.as_deref(),
            Some("device:2002")
        );
        assert_eq!(items.nodes[0].discovery_protocol.as_deref(), Some("bacnet"));
        assert_eq!(
            items.nodes[0].discovery_observed_at_unix_ms,
            Some(1_800_000_000_000)
        );
        assert_eq!(
            items.nodes[0].discovery_confidence_basis_points,
            Some(8_000)
        );
        assert_eq!(items.nodes[0].discovery_identity_evidence.len(), 1);
        assert_eq!(items.nodes[0].discovery_identity_evidence[0].value, "123");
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
