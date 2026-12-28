//! Canonical BACnet Network port contracts.
//!
//! Niagara models BACnet/IP and MS/TP as link-layer/port choices beneath the
//! BACnet network stack. AVIC therefore has one BACnet Network and shared
//! Device/Point/History/Schedule managers; transport ports select C backends.
//! This module contains engineering configuration only, never serial I/O.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const BACNET_MAX_NETWORK_NUMBER: u16 = 65_534;
pub const BACNET_MAX_SERIAL_PATH_BYTES: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPortIdentity {
    pub network_id: String,
    pub port_id: String,
    pub network_number: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPortTransport {
    Ip,
    Mstp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MstpNodeRole {
    Master,
    Slave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rs485DirectionControl {
    None,
    RtsActiveHigh,
    RtsActiveLow,
    KernelManaged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MstpPortConfig {
    pub serial_port: String,
    pub baud_rate: u32,
    pub node_role: MstpNodeRole,
    pub station_mac: u8,
    pub max_master: u8,
    pub max_info_frames: u8,
    pub direction_control: Rs485DirectionControl,
}

/// One native C BACnet worker shared by all link-layer ports.
///
/// IP and MS/TP select a link-layer inside the same BACnet process. A port
/// never creates a second protocol worker or a second Device/Point manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetPortWorkerBackend {
    BacnetCWorker,
}

/// Resolved dispatch identity for one configured BACnet link port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPortDispatch {
    pub network_id: String,
    pub port_id: String,
    pub network_number: u16,
    /// Link-layer identity must survive dispatch; the shared worker owns
    /// multiple port contexts rather than selecting one global datalink.
    pub transport: BacnetPortTransport,
    /// Present only for MS/TP. The Supervisor resolves serial_port to an
    /// exclusive inherited handle; the C worker must never open this path.
    pub mstp: Option<MstpPortConfig>,
    pub backend: BacnetPortWorkerBackend,
}

/// Resolve a configured link port to its native C transport backend.
/// Disabled ports are intentionally not dispatchable.
pub fn dispatch_for_port(
    port: &BacnetNetworkPort,
) -> Result<Option<BacnetPortDispatch>, BacnetPortConfigError> {
    port.validate()?;
    if !port.enabled {
        return Ok(None);
    }
    // Preserve the complete per-port link profile. A single worker hosts
    // independent link contexts under one shared BACnet Network/router state.
    // It must not collapse the list to one process-global selected datalink.
    let backend = BacnetPortWorkerBackend::BacnetCWorker;
    Ok(Some(BacnetPortDispatch {
        network_id: port.identity.network_id.clone(),
        port_id: port.identity.port_id.clone(),
        network_number: port.identity.network_number,
        transport: port.transport,
        mstp: port.mstp.clone(),
        backend,
    }))
}

/// Signed Station mapping from one BACnet Point to its physical Network Port.
/// This is part of the canonical engineering contract, not a Worker wire binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointPortBinding {
    pub point_id: String,
    pub device_instance: u32,
    pub port_id: String,
    pub network_number: u16,
}

/// One Supervisor launch plan for a Niagara-style BACnet Network.
///
/// All enabled ports are dispatched together to exactly one C worker process.
/// Rust owns the Station topology and serial leases; the C worker instantiates
/// the IP/MS-TP links under one shared BACnet Network Layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetNetworkDispatch {
    pub network_id: String,
    pub backend: BacnetPortWorkerBackend,
    pub ports: Vec<BacnetPortDispatch>,
}

/// Build one network-level dispatch plan; never create one worker per port.
pub fn dispatch_bacnet_network(
    ports: &[BacnetNetworkPort],
) -> Result<BacnetNetworkDispatch, BacnetPortConfigError> {
    validate_bacnet_port_set(ports)?;
    let network_id = ports[0].identity.network_id.clone();
    let mut dispatched = Vec::with_capacity(ports.len());
    for port in ports {
        if let Some(port_dispatch) = dispatch_for_port(port)? {
            dispatched.push(port_dispatch);
        }
    }
    if dispatched.is_empty() {
        return Err(BacnetPortConfigError::NoEnabledPorts);
    }
    Ok(BacnetNetworkDispatch {
        network_id,
        backend: BacnetPortWorkerBackend::BacnetCWorker,
        ports: dispatched,
    })
}

/// A link port owned by a BACnet Network. It is not a driver or manager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetNetworkPort {
    pub identity: BacnetPortIdentity,
    pub transport: BacnetPortTransport,
    pub enabled: bool,
    /// Present only for MS/TP. IP endpoint configuration is owned by the
    /// existing BACnet/IP network binding and is intentionally not duplicated.
    pub mstp: Option<MstpPortConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetPortConfigError {
    InvalidNetworkId,
    InvalidPortId,
    InvalidNetworkNumber,
    MissingMstpConfig,
    UnexpectedMstpConfig,
    InvalidSerialPath,
    UnsupportedBaudRate,
    InvalidStationMac,
    InvalidMaxMaster,
    StationMacAboveMaxMaster,
    InvalidMaxInfoFrames,
    EmptyPortSet,
    NoEnabledPorts,
    PortNetworkMismatch,
    DuplicatePortId,
    DuplicateNetworkNumber,
    DuplicateSerialPort,
}

fn valid_identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

impl BacnetNetworkPort {
    /// Validate the engineering model before it is persisted or dispatched.
    /// Runtime admission must additionally bind the port to a leased Worker.
    pub fn validate(&self) -> Result<(), BacnetPortConfigError> {
        if !valid_identity(&self.identity.network_id) {
            return Err(BacnetPortConfigError::InvalidNetworkId);
        }
        if !valid_identity(&self.identity.port_id) {
            return Err(BacnetPortConfigError::InvalidPortId);
        }
        if self.identity.network_number == 0
            || self.identity.network_number > BACNET_MAX_NETWORK_NUMBER
        {
            return Err(BacnetPortConfigError::InvalidNetworkNumber);
        }
        match (self.transport, self.mstp.as_ref()) {
            (BacnetPortTransport::Ip, None) => Ok(()),
            (BacnetPortTransport::Ip, Some(_)) => Err(BacnetPortConfigError::UnexpectedMstpConfig),
            (BacnetPortTransport::Mstp, None) => Err(BacnetPortConfigError::MissingMstpConfig),
            (BacnetPortTransport::Mstp, Some(config)) => validate_mstp_config(config),
        }
    }
}

/// Validate the complete port collection owned by one BACnet Network.
///
/// Port IDs and BACnet network numbers are unique within the network. Every
/// port must point back to the same canonical Network identity. This keeps
/// routing and discovery scoped to a port without creating transport-specific
/// Device or Point managers.
pub fn validate_bacnet_port_set(ports: &[BacnetNetworkPort]) -> Result<(), BacnetPortConfigError> {
    if ports.is_empty() {
        return Err(BacnetPortConfigError::EmptyPortSet);
    }

    let network_id = ports[0].identity.network_id.as_str();
    let mut port_ids = BTreeSet::new();
    let mut network_numbers = BTreeSet::new();
    let mut serial_ports = BTreeSet::new();

    for port in ports {
        port.validate()?;
        if port.identity.network_id != network_id {
            return Err(BacnetPortConfigError::PortNetworkMismatch);
        }
        if !port_ids.insert(port.identity.port_id.as_str()) {
            return Err(BacnetPortConfigError::DuplicatePortId);
        }
        if !network_numbers.insert(port.identity.network_number) {
            return Err(BacnetPortConfigError::DuplicateNetworkNumber);
        }
        if let Some(config) = port.mstp.as_ref() {
            if !serial_ports.insert(config.serial_port.as_str()) {
                return Err(BacnetPortConfigError::DuplicateSerialPort);
            }
        }
    }
    Ok(())
}

fn validate_mstp_config(config: &MstpPortConfig) -> Result<(), BacnetPortConfigError> {
    let path = config.serial_port.as_bytes();
    if path.is_empty()
        || path.len() > BACNET_MAX_SERIAL_PATH_BYTES
        || path.iter().any(|byte| *byte < 0x20 || *byte == 0x7f)
    {
        return Err(BacnetPortConfigError::InvalidSerialPath);
    }
    if !matches!(
        config.baud_rate,
        9_600 | 19_200 | 38_400 | 57_600 | 76_800 | 115_200
    ) {
        return Err(BacnetPortConfigError::UnsupportedBaudRate);
    }
    match config.node_role {
        MstpNodeRole::Master if config.station_mac > 127 => {
            return Err(BacnetPortConfigError::InvalidStationMac);
        }
        MstpNodeRole::Slave if !(128..=254).contains(&config.station_mac) => {
            return Err(BacnetPortConfigError::InvalidStationMac);
        }
        _ => {}
    }
    if !(1..=127).contains(&config.max_master) {
        return Err(BacnetPortConfigError::InvalidMaxMaster);
    }
    if config.node_role == MstpNodeRole::Master && config.station_mac > config.max_master {
        return Err(BacnetPortConfigError::StationMacAboveMaxMaster);
    }
    if config.max_info_frames == 0 {
        return Err(BacnetPortConfigError::InvalidMaxInfoFrames);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(transport: BacnetPortTransport, mstp: Option<MstpPortConfig>) -> BacnetNetworkPort {
        BacnetNetworkPort {
            identity: BacnetPortIdentity {
                network_id: "site-a/bacnet".into(),
                port_id: "mstp/trunk-1".into(),
                network_number: 2001,
            },
            transport,
            enabled: true,
            mstp,
        }
    }

    fn valid_mstp() -> MstpPortConfig {
        MstpPortConfig {
            serial_port: "/dev/ttyUSB0".into(),
            baud_rate: 38_400,
            node_role: MstpNodeRole::Master,
            station_mac: 10,
            max_master: 127,
            max_info_frames: 1,
            direction_control: Rs485DirectionControl::KernelManaged,
        }
    }

    #[test]
    fn ip_port_uses_the_shared_network_without_mstp_settings() {
        assert!(base(BacnetPortTransport::Ip, None).validate().is_ok());
        assert_eq!(
            base(BacnetPortTransport::Ip, Some(valid_mstp())).validate(),
            Err(BacnetPortConfigError::UnexpectedMstpConfig)
        );
    }

    #[test]
    fn mstp_is_a_port_of_the_same_network_and_requires_serial_profile() {
        assert!(base(BacnetPortTransport::Mstp, Some(valid_mstp()))
            .validate()
            .is_ok());
        assert_eq!(
            base(BacnetPortTransport::Mstp, None).validate(),
            Err(BacnetPortConfigError::MissingMstpConfig)
        );
    }

    #[test]
    fn mstp_rejects_invalid_serial_profile_and_mac_ranges() {
        let mut config = valid_mstp();
        config.baud_rate = 4_800;
        assert_eq!(
            base(BacnetPortTransport::Mstp, Some(config)).validate(),
            Err(BacnetPortConfigError::UnsupportedBaudRate)
        );

        let mut config = valid_mstp();
        config.station_mac = 128;
        assert_eq!(
            base(BacnetPortTransport::Mstp, Some(config)).validate(),
            Err(BacnetPortConfigError::InvalidStationMac)
        );

        let mut config = valid_mstp();
        config.station_mac = 20;
        config.max_master = 10;
        assert_eq!(
            base(BacnetPortTransport::Mstp, Some(config)).validate(),
            Err(BacnetPortConfigError::StationMacAboveMaxMaster)
        );
    }

    #[test]
    fn zero_network_number_is_rejected_like_niagara_bnetworkport() {
        let mut port = base(BacnetPortTransport::Ip, None);
        port.identity.network_number = 0;
        assert_eq!(
            port.validate(),
            Err(BacnetPortConfigError::InvalidNetworkNumber)
        );
    }

    #[test]
    fn mstp_rejects_invalid_path_and_reserved_network_number() {
        let mut port = base(BacnetPortTransport::Mstp, Some(valid_mstp()));
        port.mstp.as_mut().unwrap().serial_port = "bad\nport".into();
        assert_eq!(
            port.validate(),
            Err(BacnetPortConfigError::InvalidSerialPath)
        );

        let mut port = base(BacnetPortTransport::Ip, None);
        port.identity.network_number = u16::MAX;
        assert_eq!(
            port.validate(),
            Err(BacnetPortConfigError::InvalidNetworkNumber)
        );
    }

    #[test]
    fn mixed_ip_and_mstp_ports_share_one_network_and_keep_distinct_ids() {
        let mut ip = base(BacnetPortTransport::Ip, None);
        ip.identity.port_id = "ip/uplink".into();
        ip.identity.network_number = 100;
        let mut mstp = base(BacnetPortTransport::Mstp, Some(valid_mstp()));
        mstp.identity.port_id = "mstp/floor-1".into();
        mstp.identity.network_number = 200;
        assert!(validate_bacnet_port_set(&[ip, mstp]).is_ok());
    }

    #[test]
    fn port_set_rejects_empty_sets_mixed_networks_and_duplicate_identity() {
        assert_eq!(
            validate_bacnet_port_set(&[]),
            Err(BacnetPortConfigError::EmptyPortSet)
        );

        let mut ip = base(BacnetPortTransport::Ip, None);
        ip.identity.port_id = "ip/uplink".into();
        let mut mstp = base(BacnetPortTransport::Mstp, Some(valid_mstp()));
        mstp.identity.network_id = "other-network".into();
        mstp.identity.port_id = "mstp/floor-1".into();
        assert_eq!(
            validate_bacnet_port_set(&[ip.clone(), mstp]),
            Err(BacnetPortConfigError::PortNetworkMismatch)
        );

        let mut duplicate_id = ip.clone();
        duplicate_id.identity.network_number = 200;
        assert_eq!(
            validate_bacnet_port_set(&[ip.clone(), duplicate_id]),
            Err(BacnetPortConfigError::DuplicatePortId)
        );

        let mut duplicate_network = ip.clone();
        duplicate_network.identity.port_id = "ip/secondary".into();
        assert_eq!(
            validate_bacnet_port_set(&[ip, duplicate_network]),
            Err(BacnetPortConfigError::DuplicateNetworkNumber)
        );

        let mut mstp_a = base(BacnetPortTransport::Mstp, Some(valid_mstp()));
        mstp_a.identity.port_id = "mstp/a".into();
        mstp_a.identity.network_number = 300;
        let mut mstp_b = mstp_a.clone();
        mstp_b.identity.port_id = "mstp/b".into();
        mstp_b.identity.network_number = 301;
        assert_eq!(
            validate_bacnet_port_set(&[mstp_a, mstp_b]),
            Err(BacnetPortConfigError::DuplicateSerialPort)
        );
    }

    #[test]
    fn shared_network_routes_each_port_to_its_c_transport_backend() {
        let mut ip = base(BacnetPortTransport::Ip, None);
        ip.identity.port_id = "ip/uplink".into();
        let mut mstp = base(BacnetPortTransport::Mstp, Some(valid_mstp()));
        mstp.identity.port_id = "mstp/floor-1".into();

        let ip_route = dispatch_for_port(&ip).unwrap().unwrap();
        let mstp_route = dispatch_for_port(&mstp).unwrap().unwrap();
        assert_eq!(ip_route.network_id, mstp_route.network_id);
        assert_ne!(ip_route.port_id, mstp_route.port_id);
        assert_eq!(ip_route.backend, BacnetPortWorkerBackend::BacnetCWorker);
        assert_eq!(mstp_route.backend, BacnetPortWorkerBackend::BacnetCWorker);
        assert_eq!(ip_route.backend, mstp_route.backend);
        assert_eq!(ip_route.transport, BacnetPortTransport::Ip);
        assert_eq!(ip_route.mstp, None);
        assert_eq!(mstp_route.transport, BacnetPortTransport::Mstp);
        assert_eq!(mstp_route.mstp, Some(valid_mstp()));
    }

    #[test]
    fn network_dispatch_keeps_all_enabled_ports_under_one_worker() {
        let mut ip = base(BacnetPortTransport::Ip, None);
        ip.identity.port_id = "ip/uplink".into();
        ip.identity.network_number = 100;
        let mut mstp = base(BacnetPortTransport::Mstp, Some(valid_mstp()));
        mstp.identity.port_id = "mstp/floor-1".into();
        mstp.identity.network_number = 200;

        let plan = dispatch_bacnet_network(&[ip, mstp]).unwrap();
        assert_eq!(plan.network_id, "site-a/bacnet");
        assert_eq!(plan.backend, BacnetPortWorkerBackend::BacnetCWorker);
        assert_eq!(plan.ports.len(), 2);
        assert_eq!(plan.ports[0].transport, BacnetPortTransport::Ip);
        assert_eq!(plan.ports[1].transport, BacnetPortTransport::Mstp);
        assert_ne!(plan.ports[0].port_id, plan.ports[1].port_id);
    }

    #[test]
    fn network_dispatch_rejects_a_network_with_only_disabled_ports() {
        let mut disabled = base(BacnetPortTransport::Ip, None);
        disabled.enabled = false;
        assert_eq!(
            dispatch_bacnet_network(&[disabled]),
            Err(BacnetPortConfigError::NoEnabledPorts)
        );
    }

    #[test]
    fn disabled_port_is_not_dispatched_and_invalid_port_fails_closed() {
        let mut disabled = base(BacnetPortTransport::Mstp, Some(valid_mstp()));
        disabled.enabled = false;
        assert_eq!(dispatch_for_port(&disabled), Ok(None));

        let mut invalid = disabled;
        invalid.mstp = None;
        assert_eq!(
            dispatch_for_port(&invalid),
            Err(BacnetPortConfigError::MissingMstpConfig)
        );
    }

    #[test]
    fn slave_mac_range_is_separate_from_master_range() {
        let mut config = valid_mstp();
        config.node_role = MstpNodeRole::Slave;
        config.station_mac = 200;
        assert!(base(BacnetPortTransport::Mstp, Some(config))
            .validate()
            .is_ok());
    }
}
