//! Read-only engineering tree projection for the HTML Workbench.
//!
//! The projection is built only from validated canonical project/station
//! snapshots. It contains configuration identity and hierarchy, never live
//! values, command state, inferred device metadata, or protocol I/O.

use crate::project_model::{Application, ApplicationKind, ExecutionTarget, SystemProject};
use crate::station_model::{StationModel, StationModelError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const ENGINEERING_TREE_SCHEMA_VERSION: u16 = 1;
pub const MAX_TREE_NODES: usize = 500_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineeringNodeKind {
    Project,
    Application,
    Station,
    Network,
    ProtocolChannel,
    Device,
    Point,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineeringTreeNode {
    /// Type-qualified stable identity, not a positional array index.
    pub node_id: String,
    /// Original canonical model identity.
    pub object_id: String,
    pub kind: EngineeringNodeKind,
    pub label: String,
    pub parent_id: Option<String>,
    pub attributes: BTreeMap<String, String>,
    pub children: Vec<EngineeringTreeNode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineeringTreeDocument {
    pub schema_version: u16,
    pub project_id: String,
    pub project_revision: u64,
    pub nodes: Vec<EngineeringTreeNode>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineeringTreeError {
    InvalidProjectIdentity,
    DuplicateApplicationId(String),
    DuplicateStationId(String),
    Station(StationModelError),
    StationNotBoundToProject(String),
    ProjectReferencesMissingStation(String),
    TooManyNodes,
}

fn node_id(kind: EngineeringNodeKind, id: &str) -> String {
    let prefix = match kind {
        EngineeringNodeKind::Project => "project",
        EngineeringNodeKind::Application => "application",
        EngineeringNodeKind::Station => "station",
        EngineeringNodeKind::Network => "network",
        EngineeringNodeKind::ProtocolChannel => "channel",
        EngineeringNodeKind::Device => "device",
        EngineeringNodeKind::Point => "point",
    };
    format!("{prefix}/{id}")
}

fn node(
    kind: EngineeringNodeKind,
    object_id: &str,
    label: &str,
    parent_id: Option<String>,
) -> EngineeringTreeNode {
    EngineeringTreeNode {
        node_id: node_id(kind, object_id),
        object_id: object_id.to_owned(),
        kind,
        label: label.to_owned(),
        parent_id,
        attributes: BTreeMap::new(),
        children: Vec::new(),
    }
}

fn application_station_id(application: &Application) -> Option<&str> {
    match (&application.kind, &application.target) {
        (
            ApplicationKind::Controller,
            ExecutionTarget::ControllerStation { station_id, .. },
        ) => Some(station_id),
        _ => None,
    }
}

/// Build a deterministic project → station → network → channel → device → point
/// projection. A Station is included only when a ControllerStation application
/// explicitly binds it; the function never guesses a parent from a name or ID.
pub fn build_engineering_tree(
    project: &SystemProject,
    stations: &[StationModel],
) -> Result<EngineeringTreeDocument, EngineeringTreeError> {
    if project.id.trim().is_empty() || project.name.trim().is_empty() || project.revision == 0 {
        return Err(EngineeringTreeError::InvalidProjectIdentity);
    }

    let mut application_ids = BTreeSet::new();
    let mut referenced_stations = BTreeSet::new();
    for application in &project.applications {
        if !application_ids.insert(application.id.as_str()) {
            return Err(EngineeringTreeError::DuplicateApplicationId(
                application.id.clone(),
            ));
        }
        if let Some(station_id) = application_station_id(application) {
            referenced_stations.insert(station_id);
        }
    }

    let mut station_by_id = BTreeMap::new();
    for station in stations {
        station
            .validate()
            .map_err(EngineeringTreeError::Station)?;
        if station_by_id.insert(station.id.as_str(), station).is_some() {
            return Err(EngineeringTreeError::DuplicateStationId(station.id.clone()));
        }
    }

    for station_id in &referenced_stations {
        if !station_by_id.contains_key(station_id) {
            return Err(EngineeringTreeError::ProjectReferencesMissingStation(
                (*station_id).to_owned(),
            ));
        }
    }
    for station_id in station_by_id.keys() {
        if !referenced_stations.contains(station_id) {
            return Err(EngineeringTreeError::StationNotBoundToProject(
                (*station_id).to_owned(),
            ));
        }
    }

    let project_node_id = node_id(EngineeringNodeKind::Project, &project.id);
    let mut root = node(
        EngineeringNodeKind::Project,
        &project.id,
        &project.name,
        None,
    );

    // Applications are explicit project objects. Station nodes are projected
    // as project children, with their ownership established by ControllerStation.
    for application in &project.applications {
        root.children.push(node(
            EngineeringNodeKind::Application,
            &application.id,
            &application.name,
            Some(project_node_id.clone()),
        ));
    }

    let mut ordered_station_ids: Vec<&str> = referenced_stations.into_iter().collect();
    ordered_station_ids.sort_unstable();
    for station_id in ordered_station_ids {
        let station = station_by_id[station_id];
        let station_node_id = node_id(EngineeringNodeKind::Station, &station.id);
        let mut station_node = node(
            EngineeringNodeKind::Station,
            &station.id,
            &station.name,
            Some(project_node_id.clone()),
        );
        for network in &station.networks {
            let network_node_id = node_id(EngineeringNodeKind::Network, &network.id);
            let mut network_node = node(
                EngineeringNodeKind::Network,
                &network.id,
                &network.name,
                Some(station_node_id.clone()),
            );
            network_node.attributes.insert(
                "network_kind".into(),
                match network.kind {
                    crate::station_model::NetworkKind::Ethernet => "ethernet",
                    crate::station_model::NetworkKind::SerialRs485 => "serial_rs485",
                }
                .into(),
            );
            for channel in &network.channels {
                let channel_node_id =
                    node_id(EngineeringNodeKind::ProtocolChannel, &channel.id);
                let mut channel_node = node(
                    EngineeringNodeKind::ProtocolChannel,
                    &channel.id,
                    &channel.name,
                    Some(network_node_id.clone()),
                );
                let protocol_name = match channel.settings.protocol() {
                    crate::station_model::ChannelProtocol::BacnetIp => "bacnet_ip",
                    crate::station_model::ChannelProtocol::BacnetMstp => "bacnet_mstp",
                    crate::station_model::ChannelProtocol::ModbusTcp => "modbus_tcp",
                    crate::station_model::ChannelProtocol::ModbusRtu => "modbus_rtu",
                };
                channel_node
                    .attributes
                    .insert("protocol".into(), protocol_name.into());
                for device in &channel.devices {
                    let device_node_id = node_id(EngineeringNodeKind::Device, &device.id);
                    let mut device_node = node(
                        EngineeringNodeKind::Device,
                        &device.id,
                        &device.name,
                        Some(channel_node_id.clone()),
                    );
                    for point in &device.points {
                        let mut point_node = node(
                            EngineeringNodeKind::Point,
                            &point.id,
                            &point.name,
                            Some(device_node_id.clone()),
                        );
                        point_node.attributes.insert(
                            "value_type".into(),
                            format!("{:?}", point.value_type).to_ascii_lowercase(),
                        );
                        if !point.unit.is_empty() {
                            point_node
                                .attributes
                                .insert("unit".into(), point.unit.clone());
                        }
                        device_node.children.push(point_node);
                    }
                    channel_node.children.push(device_node);
                }
                network_node.children.push(channel_node);
            }
            station_node.children.push(network_node);
        }
        root.children.push(station_node);
    }

    let count = count_nodes(&root);
    if count > MAX_TREE_NODES {
        return Err(EngineeringTreeError::TooManyNodes);
    }

    Ok(EngineeringTreeDocument {
        schema_version: ENGINEERING_TREE_SCHEMA_VERSION,
        project_id: project.id.clone(),
        project_revision: project.revision,
        nodes: vec![root],
    })
}

fn count_nodes(node: &EngineeringTreeNode) -> usize {
    1 + node.children.iter().map(count_nodes).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_model::{Application, FbdPage};
    use crate::station_model::{
        ChannelSettings, DeviceAddress, Network, NetworkKind, PointSource, PointValueType,
        ProtocolChannel, ProtocolDevice, ProtocolPoint, StationModel,
    };
    use crate::FbdGraph;

    fn fixture() -> (SystemProject, Vec<StationModel>) {
        let project = SystemProject {
            id: "project-a".into(),
            name: "Building A".into(),
            revision: 4,
            applications: vec![Application {
                id: "controller-app".into(),
                name: "AHU Controller".into(),
                kind: ApplicationKind::Controller,
                target: ExecutionTarget::ControllerStation {
                    controller_id: "ctrl-1".into(),
                    station_id: "station-a".into(),
                },
                revision: 2,
                graph: FbdGraph::default(),
                pages: vec![FbdPage {
                    id: "main".into(),
                    label: "Main".into(),
                    order: 0,
                    block_ids: vec![],
                }],
            }],
        };
        let station = StationModel {
            id: "station-a".into(),
            name: "AHU Station".into(),
            revision: 3,
            networks: vec![Network {
                id: "net-ip".into(),
                name: "BACnet IP".into(),
                kind: NetworkKind::Ethernet,
                endpoint: "eth0".into(),
                channels: vec![ProtocolChannel {
                    id: "bacnet".into(),
                    name: "BACnet/IP".into(),
                    settings: ChannelSettings::BacnetIp { udp_port: 47808 },
                    devices: vec![ProtocolDevice {
                        id: "device-1".into(),
                        name: "AHU-1".into(),
                        address: DeviceAddress::BacnetIp {
                            device_instance: 1001,
                            host: None,
                        },
                        points: vec![ProtocolPoint {
                            id: "point-sat".into(),
                            name: "Supply Air Temperature".into(),
                            source: PointSource::BacnetObject {
                                object_type: "analog_input".into(),
                                instance: 1,
                                property_id: 85,
                            },
                            value_type: PointValueType::F64,
                            unit: "degC".into(),
                        }],
                    }],
                }],
            }],
        };
        (project, vec![station])
    }

    #[test]
    fn projects_full_station_hierarchy_with_stable_typed_ids() {
        let (project, stations) = fixture();
        let tree = build_engineering_tree(&project, &stations).unwrap();
        assert_eq!(tree.schema_version, 1);
        let root = &tree.nodes[0];
        assert_eq!(root.node_id, "project/project-a");
        assert_eq!(root.children[0].node_id, "application/controller-app");
        let station = &root.children[1];
        assert_eq!(station.node_id, "station/station-a");
        let channel = &station.children[0].children[0];
        assert_eq!(
            channel.attributes.get("protocol").unwrap(),
            "bacnet_ip"
        );
        let point = &channel.children[0].children[0];
        assert_eq!(point.node_id, "point/point-sat");
        assert_eq!(point.attributes.get("unit").unwrap(), "degC");
    }

    #[test]
    fn rejects_station_that_is_not_explicitly_bound_to_project() {
        let (mut project, stations) = fixture();
        project.applications.clear();
        assert_eq!(
            build_engineering_tree(&project, &stations),
            Err(EngineeringTreeError::StationNotBoundToProject(
                "station-a".into()
            ))
        );
    }

    #[test]
    fn rejects_missing_station_in_controller_station_binding() {
        let (project, _) = fixture();
        assert_eq!(
            build_engineering_tree(&project, &[]),
            Err(EngineeringTreeError::ProjectReferencesMissingStation(
                "station-a".into()
            ))
        );
    }

    #[test]
    fn rejects_duplicate_station_ids() {
        let (project, mut stations) = fixture();
        stations.push(stations[0].clone());
        assert_eq!(
            build_engineering_tree(&project, &stations),
            Err(EngineeringTreeError::DuplicateStationId(
                "station-a".into()
            ))
        );
    }
}
