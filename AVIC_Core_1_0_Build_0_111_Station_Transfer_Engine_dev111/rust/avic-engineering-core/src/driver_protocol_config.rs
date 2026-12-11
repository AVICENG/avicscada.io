//! Typed, versioned protocol settings used by the Station schema.
//!
//! These settings are deliberately separate from generic IP/serial transport
//! bindings. A transport endpoint is not enough to infer BACnet or Modbus
//! protocol behavior. Legacy Station documents must map to Unconfigured;
//! this module never supplies protocol defaults during migration.

use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

use crate::station_model::TransportKind;

pub const MAX_PROTOCOL_HOST_BYTES: usize = 253;
pub const MIN_PROTOCOL_TIMEOUT_MS: u32 = 50;
pub const MAX_PROTOCOL_TIMEOUT_MS: u32 = 120_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "settings", rename_all = "snake_case")]
pub enum DriverProtocolConfiguration {
    Unconfigured {
        protocol_id: String,
        transport: TransportKind,
    },
    BacnetIp(BacnetIpSettings),
    ModbusTcp(ModbusTcpSettings),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetSegmentation {
    None,
    Transmit,
    Receive,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetMaxApduLength {
    Bytes50,
    Bytes128,
    Bytes206,
    Bytes480,
    Bytes1024,
    Bytes1476,
}

impl BacnetMaxApduLength {
    pub const fn bytes(self) -> u16 {
        match self {
            Self::Bytes50 => 50,
            Self::Bytes128 => 128,
            Self::Bytes206 => 206,
            Self::Bytes480 => 480,
            Self::Bytes1024 => 1024,
            Self::Bytes1476 => 1476,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetIpSettings {
    /// Explicitly configured BACnet/IP UDP port. No implicit 47808 default.
    pub udp_port: u16,
    pub max_apdu_length: BacnetMaxApduLength,
    pub segmentation: BacnetSegmentation,
    pub network_number: Option<u16>,
    pub bbmd: Option<BacnetBbmdSettings>,
    pub foreign_device_registration: Option<BacnetForeignDeviceSettings>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetBbmdSettings {
    pub ipv4_address: String,
    pub udp_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetForeignDeviceSettings {
    pub bbmd_ipv4_address: String,
    pub bbmd_udp_port: u16,
    pub registration_ttl_seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModbusTcpSettings {
    /// Explicitly configured Modbus/TCP endpoint port.
    pub tcp_port: u16,
    pub connect_timeout_ms: u32,
    pub response_timeout_ms: u32,
    pub retries: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverProtocolConfigError {
    InvalidProtocolId,
    ProtocolMismatch,
    TransportMismatch,
    InvalidUdpPort,
    InvalidTcpPort,
    InvalidNetworkNumber,
    InvalidIpv4Address,
    InvalidBbmdPort,
    ConflictingBacnetBbmdModes,
    InvalidRegistrationTtl,
    InvalidTimeout,
    InvalidRetryCount,
}

impl DriverProtocolConfiguration {
    /// Validate both the protocol family declared by the canonical driver
    /// manifest and the transport selected for this driver instance.
    pub fn validate_for_manifest(
        &self,
        manifest_protocol: &str,
        transport: TransportKind,
    ) -> Result<(), DriverProtocolConfigError> {
        let expected_protocol = match self {
            Self::Unconfigured { protocol_id, .. } => protocol_id.as_str(),
            Self::BacnetIp(_) => "bacnet",
            Self::ModbusTcp(_) => "modbus",
        };
        if !manifest_protocol.eq_ignore_ascii_case(expected_protocol) {
            return Err(DriverProtocolConfigError::ProtocolMismatch);
        }
        self.validate(transport)
    }

    pub fn validate(&self, transport: TransportKind) -> Result<(), DriverProtocolConfigError> {
        match self {
            Self::Unconfigured {
                protocol_id,
                transport: configured_transport,
            } => {
                if protocol_id.trim().is_empty()
                    || protocol_id.len() > 128
                    || !protocol_id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
                {
                    return Err(DriverProtocolConfigError::InvalidProtocolId);
                }
                if *configured_transport != transport {
                    return Err(DriverProtocolConfigError::TransportMismatch);
                }
                Ok(())
            }
            Self::BacnetIp(settings) => {
                if transport != TransportKind::Ip {
                    return Err(DriverProtocolConfigError::TransportMismatch);
                }
                validate_bacnet_ip(settings)
            }
            Self::ModbusTcp(settings) => {
                if transport != TransportKind::Ip {
                    return Err(DriverProtocolConfigError::TransportMismatch);
                }
                validate_modbus_tcp(settings)
            }
        }
    }
}

fn validate_bacnet_ip(settings: &BacnetIpSettings) -> Result<(), DriverProtocolConfigError> {
    if settings.udp_port == 0 {
        return Err(DriverProtocolConfigError::InvalidUdpPort);
    }
    if settings
        .network_number
        .is_some_and(|number| number == u16::MAX)
    {
        return Err(DriverProtocolConfigError::InvalidNetworkNumber);
    }
    if settings.bbmd.is_some() && settings.foreign_device_registration.is_some() {
        return Err(DriverProtocolConfigError::ConflictingBacnetBbmdModes);
    }
    if let Some(bbmd) = &settings.bbmd {
        validate_ipv4(&bbmd.ipv4_address)?;
        if bbmd.udp_port == 0 {
            return Err(DriverProtocolConfigError::InvalidBbmdPort);
        }
    }
    if let Some(foreign) = &settings.foreign_device_registration {
        validate_ipv4(&foreign.bbmd_ipv4_address)?;
        if foreign.bbmd_udp_port == 0 {
            return Err(DriverProtocolConfigError::InvalidBbmdPort);
        }
        if foreign.registration_ttl_seconds == 0 || foreign.registration_ttl_seconds > 86_400 {
            return Err(DriverProtocolConfigError::InvalidRegistrationTtl);
        }
    }
    Ok(())
}

fn validate_modbus_tcp(settings: &ModbusTcpSettings) -> Result<(), DriverProtocolConfigError> {
    if settings.tcp_port == 0 {
        return Err(DriverProtocolConfigError::InvalidTcpPort);
    }
    if !valid_timeout(settings.connect_timeout_ms) || !valid_timeout(settings.response_timeout_ms) {
        return Err(DriverProtocolConfigError::InvalidTimeout);
    }
    if settings.retries > 10 {
        return Err(DriverProtocolConfigError::InvalidRetryCount);
    }
    Ok(())
}

fn valid_timeout(timeout_ms: u32) -> bool {
    (MIN_PROTOCOL_TIMEOUT_MS..=MAX_PROTOCOL_TIMEOUT_MS).contains(&timeout_ms)
}

fn validate_ipv4(address: &str) -> Result<(), DriverProtocolConfigError> {
    if address.len() > MAX_PROTOCOL_HOST_BYTES || address.parse::<Ipv4Addr>().is_err() {
        return Err(DriverProtocolConfigError::InvalidIpv4Address);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_driver_configuration_is_explicitly_unconfigured() {
        let config = DriverProtocolConfiguration::Unconfigured {
            protocol_id: "bacnet".into(),
            transport: TransportKind::Ip,
        };
        assert_eq!(config.validate(TransportKind::Ip), Ok(()));
    }

    #[test]
    fn bacnet_ip_requires_explicit_port_and_validates_bbmd_mode() {
        let settings = BacnetIpSettings {
            udp_port: 47808,
            max_apdu_length: BacnetMaxApduLength::Bytes1476,
            segmentation: BacnetSegmentation::Both,
            network_number: Some(1),
            bbmd: Some(BacnetBbmdSettings {
                ipv4_address: "192.0.2.10".into(),
                udp_port: 47808,
            }),
            foreign_device_registration: None,
        };
        assert_eq!(
            DriverProtocolConfiguration::BacnetIp(settings.clone()).validate(TransportKind::Ip),
            Ok(())
        );

        let mut conflicting = settings;
        conflicting.foreign_device_registration = Some(BacnetForeignDeviceSettings {
            bbmd_ipv4_address: "192.0.2.20".into(),
            bbmd_udp_port: 47808,
            registration_ttl_seconds: 300,
        });
        assert_eq!(
            DriverProtocolConfiguration::BacnetIp(conflicting).validate(TransportKind::Ip),
            Err(DriverProtocolConfigError::ConflictingBacnetBbmdModes)
        );
    }

    #[test]
    fn bacnet_ip_rejects_zero_port_and_non_ipv4_bbmd() {
        let mut settings = BacnetIpSettings {
            udp_port: 0,
            max_apdu_length: BacnetMaxApduLength::Bytes480,
            segmentation: BacnetSegmentation::None,
            network_number: None,
            bbmd: None,
            foreign_device_registration: None,
        };
        assert_eq!(
            DriverProtocolConfiguration::BacnetIp(settings.clone()).validate(TransportKind::Ip),
            Err(DriverProtocolConfigError::InvalidUdpPort)
        );
        settings.udp_port = 47808;
        settings.bbmd = Some(BacnetBbmdSettings {
            ipv4_address: "bacnet-gateway.local".into(),
            udp_port: 47808,
        });
        assert_eq!(
            DriverProtocolConfiguration::BacnetIp(settings).validate(TransportKind::Ip),
            Err(DriverProtocolConfigError::InvalidIpv4Address)
        );
    }

    #[test]
    fn modbus_tcp_settings_are_typed_and_bounded() {
        let settings = ModbusTcpSettings {
            tcp_port: 502,
            connect_timeout_ms: 2_000,
            response_timeout_ms: 1_000,
            retries: 2,
        };
        assert_eq!(
            DriverProtocolConfiguration::ModbusTcp(settings.clone()).validate(TransportKind::Ip),
            Ok(())
        );

        let mut invalid = settings;
        invalid.response_timeout_ms = 10;
        assert_eq!(
            DriverProtocolConfiguration::ModbusTcp(invalid).validate(TransportKind::Ip),
            Err(DriverProtocolConfigError::InvalidTimeout)
        );
    }

    #[test]
    fn typed_settings_must_match_canonical_manifest_protocol() {
        let bacnet = DriverProtocolConfiguration::BacnetIp(BacnetIpSettings {
            udp_port: 47808,
            max_apdu_length: BacnetMaxApduLength::Bytes480,
            segmentation: BacnetSegmentation::None,
            network_number: None,
            bbmd: None,
            foreign_device_registration: None,
        });
        assert_eq!(
            bacnet.validate_for_manifest("bacnet", TransportKind::Ip),
            Ok(())
        );
        assert_eq!(
            bacnet.validate_for_manifest("modbus", TransportKind::Ip),
            Err(DriverProtocolConfigError::ProtocolMismatch)
        );
    }

    #[test]
    fn typed_settings_must_match_canonical_manifest_protocol() {
        let config = DriverProtocolConfiguration::ModbusTcp(ModbusTcpSettings {
            tcp_port: 502,
            connect_timeout_ms: 2_000,
            response_timeout_ms: 1_000,
            retries: 1,
        });
        assert_eq!(
            config.validate(TransportKind::Serial),
            Err(DriverProtocolConfigError::TransportMismatch)
        );
    }
}
