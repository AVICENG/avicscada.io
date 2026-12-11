//! Read-only enumeration of host network adapters and serial endpoints.
//!
//! This module reports selectable host resources only. It never opens a
//! network adapter or serial port. A selected serial endpoint is still opened
//! exclusively by the Rust Supervisor through `SerialLease`; inventory is
//! not a lease and does not guarantee that a resource remains available.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;

use network_interface::{NetworkInterface, NetworkInterfaceConfig};

pub const HOST_RESOURCE_INVENTORY_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostResourceInventory {
    pub schema_version: u16,
    pub network_adapters: Vec<NetworkAdapterResource>,
    pub serial_ports: Vec<SerialPortResource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkAdapterResource {
    /// Opaque host-local identifier. Never use a display name as an API key.
    pub resource_id: String,
    pub display_name: String,
    pub interface_index: u32,
    pub addresses: Vec<String>,
    pub internal: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialPortResource {
    /// Opaque host-local identifier. The USB serial number is never returned.
    pub resource_id: String,
    pub port_name: String,
    pub transport: SerialTransportKind,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialTransportKind {
    Usb,
    Pci,
    Bluetooth,
    Unknown,
}

/// Enumerate the current host without acquiring or changing any resource.
///
/// Enumeration is deliberately separate from Supervisor lease acquisition:
/// callers must treat the returned list as a snapshot and handle stale IDs.
pub fn enumerate_host_resources() -> io::Result<HostResourceInventory> {
    let interfaces = NetworkInterface::show().map_err(|error| {
        io::Error::other(format!("network adapter enumeration failed: {error:?}"))
    })?;

    let mut network_adapters = interfaces
        .into_iter()
        .map(|interface| {
            let identity = format!(
                "avic-network-adapter-v1\0{}\0{}\0{}",
                interface.index,
                interface.name,
                interface.mac_addr.as_deref().unwrap_or("")
            );
            let mut addresses = interface
                .addr
                .iter()
                .map(|address| address.ip().to_string())
                .collect::<Vec<_>>();
            addresses.sort();
            addresses.dedup();

            NetworkAdapterResource {
                resource_id: opaque_resource_id("net", &identity),
                display_name: interface.name,
                interface_index: interface.index,
                addresses,
                internal: interface.internal,
            }
        })
        .collect::<Vec<_>>();
    network_adapters.sort_by(|left, right| {
        left.display_name
            .cmp(&right.display_name)
            .then(left.interface_index.cmp(&right.interface_index))
    });

    let ports = serialport::available_ports()
        .map_err(|error| io::Error::other(format!("serial port enumeration failed: {error}")))?;
    let mut serial_ports = ports
        .into_iter()
        .map(|port| {
            let (transport, manufacturer, product, identity_hint) = match port.port_type {
                serialport::SerialPortType::UsbPort(info) => {
                    let hint = format!(
                        "usb:{:04x}:{:04x}:{}",
                        info.vid,
                        info.pid,
                        info.serial_number.as_deref().unwrap_or("")
                    );
                    (
                        SerialTransportKind::Usb,
                        info.manufacturer,
                        info.product,
                        hint,
                    )
                }
                serialport::SerialPortType::PciPort => {
                    (SerialTransportKind::Pci, None, None, "pci".to_owned())
                }
                serialport::SerialPortType::BluetoothPort => (
                    SerialTransportKind::Bluetooth,
                    None,
                    None,
                    "bluetooth".to_owned(),
                ),
                serialport::SerialPortType::Unknown => (
                    SerialTransportKind::Unknown,
                    None,
                    None,
                    "unknown".to_owned(),
                ),
            };
            let identity = format!("avic-serial-port-v1\0{}\0{}", port.port_name, identity_hint);
            SerialPortResource {
                resource_id: opaque_resource_id("serial", &identity),
                port_name: port.port_name,
                transport,
                manufacturer,
                product,
            }
        })
        .collect::<Vec<_>>();
    serial_ports.sort_by(|left, right| left.port_name.cmp(&right.port_name));

    Ok(HostResourceInventory {
        schema_version: HOST_RESOURCE_INVENTORY_SCHEMA_VERSION,
        network_adapters,
        serial_ports,
    })
}

fn opaque_resource_id(prefix: &str, stable_identity: &str) -> String {
    let digest = Sha256::digest(stable_identity.as_bytes());
    let mut suffix = String::with_capacity(24);
    for byte in digest.iter().take(12) {
        use std::fmt::Write as _;
        let _ = write!(suffix, "{byte:02x}");
    }
    format!("{prefix}-{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_adapter_resource_id_is_stable_and_does_not_expose_identity() {
        let identity = "avic-network-adapter-v1\0ifindex=7\0eth0\x000:11:22:33:44:55";
        let first = opaque_resource_id("net", identity);
        let second = opaque_resource_id("net", identity);

        assert_eq!(first, second);
        assert!(first.starts_with("net-"));
        assert_eq!(first.len(), 28);
        assert!(!first.contains("eth0"));
        assert!(!first.contains("00:11:22:33:44:55"));
    }

    #[test]
    fn serial_resource_id_is_stable_and_does_not_expose_usb_serial() {
        let identity = "avic-serial-port-v1\0COM12\0usb:0403:6001:DEVICE-SERIAL-123";
        let first = opaque_resource_id("serial", identity);
        let second = opaque_resource_id("serial", identity);

        assert_eq!(first, second);
        assert!(first.starts_with("serial-"));
        assert_eq!(first.len(), 31);
        assert!(!first.contains("COM12"));
        assert!(!first.contains("DEVICE-SERIAL-123"));
    }

    #[test]
    fn enumerates_current_host_resources_without_opening_them() {
        let inventory =
            enumerate_host_resources().expect("host inventory enumeration must succeed");
        assert_eq!(
            inventory.schema_version,
            HOST_RESOURCE_INVENTORY_SCHEMA_VERSION
        );

        let network_ids = inventory
            .network_adapters
            .iter()
            .map(|resource| resource.resource_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let serial_ids = inventory
            .serial_ports
            .iter()
            .map(|resource| resource.resource_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(network_ids.len(), inventory.network_adapters.len());
        assert_eq!(serial_ids.len(), inventory.serial_ports.len());
        assert!(inventory
            .network_adapters
            .windows(2)
            .all(|pair| pair[0].display_name <= pair[1].display_name));
        assert!(inventory
            .serial_ports
            .windows(2)
            .all(|pair| pair[0].port_name <= pair[1].port_name));
    }

    #[test]
    fn inventory_schema_version_is_explicit() {
        assert_eq!(HOST_RESOURCE_INVENTORY_SCHEMA_VERSION, 1);
    }
}
