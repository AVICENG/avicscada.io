//! Typed request/response envelope for inbound BACnet server APDUs.
//!
//! The C Worker owns APDU decoding/encoding and transport metadata only.
//! Rust owns Station lookup, authority, generation/epoch checks, mutation,
//! persistence and audit. A response is usable only for the exact request,
//! invoke ID, service, generation and Worker epoch that produced it.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroize;

pub const BACNET_SERVER_RPC_SCHEMA_VERSION: u16 = 1;
pub const BACNET_SERVER_RPC_MAX_DEADLINE_MS: u32 = 30_000;
pub const BACNET_SERVER_RPC_MAX_SOURCE_BYTES: usize = 96;

pub const BACNET_COV_DELIVERY_RPC_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetCovDeliveryAction {
    Claim,
    Complete,
    Fail,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovDeliveryRequest {
    pub schema_version: u16,
    pub rpc_id: String,
    pub action: BacnetCovDeliveryAction,
    pub station_generation: u64,
    pub worker_epoch: u64,
    #[serde(default)]
    pub lease_ms: Option<u64>,
    #[serde(default)]
    pub delivery_id: Option<u64>,
}

impl BacnetCovDeliveryRequest {
    pub fn validate(&self) -> Result<(), BacnetCovDeliveryRpcError> {
        if self.schema_version != BACNET_COV_DELIVERY_RPC_SCHEMA_VERSION {
            return Err(BacnetCovDeliveryRpcError::UnsupportedSchema);
        }
        if !valid_uuid(&self.rpc_id) {
            return Err(BacnetCovDeliveryRpcError::InvalidRpcId);
        }
        if self.station_generation == 0 || self.worker_epoch == 0 {
            return Err(BacnetCovDeliveryRpcError::InvalidFence);
        }
        match self.action {
            BacnetCovDeliveryAction::Claim
                if self
                    .lease_ms
                    .is_some_and(|lease| (1..=60_000).contains(&lease))
                    && self.delivery_id.is_none() =>
            {
                Ok(())
            }
            BacnetCovDeliveryAction::Complete | BacnetCovDeliveryAction::Fail
                if self.lease_ms.is_none()
                    && self.delivery_id.is_some_and(|delivery_id| delivery_id > 0) =>
            {
                Ok(())
            }
            _ => Err(BacnetCovDeliveryRpcError::InvalidActionPayload),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetCovDeliveryResponse {
    pub schema_version: u16,
    pub rpc_id: String,
    pub action: BacnetCovDeliveryAction,
    pub station_generation: u64,
    pub worker_epoch: u64,
    pub lease: Option<avic_engineering_core::bacnet_server_cov_publish::BacnetCovDeliveryLease>,
}

impl BacnetCovDeliveryResponse {
    pub fn validate_for(
        &self,
        request: &BacnetCovDeliveryRequest,
    ) -> Result<(), BacnetCovDeliveryRpcError> {
        if self.schema_version != BACNET_COV_DELIVERY_RPC_SCHEMA_VERSION {
            return Err(BacnetCovDeliveryRpcError::UnsupportedSchema);
        }
        if self.rpc_id != request.rpc_id
            || self.action != request.action
            || self.station_generation != request.station_generation
            || self.worker_epoch != request.worker_epoch
        {
            return Err(BacnetCovDeliveryRpcError::CorrelationMismatch);
        }
        if request.action != BacnetCovDeliveryAction::Claim && self.lease.is_some() {
            return Err(BacnetCovDeliveryRpcError::InvalidResponsePayload);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCovDeliveryRpcError {
    UnsupportedSchema,
    InvalidRpcId,
    InvalidFence,
    InvalidActionPayload,
    CorrelationMismatch,
    InvalidResponsePayload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetServerRpcTransport {
    BacnetIp,
    /// Routed BACnet MS/TP peer. `source` is `mstp://<network>/<mac>`;
    /// source_port is zero because MS/TP has no UDP port.
    BacnetMstp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetServerRpcService {
    ReadProperty,
    WriteProperty,
    ReadPropertyMultiple,
    WritePropertyMultiple,
    ReadRange,
    AtomicReadFile,
    AtomicWriteFile,
    SubscribeCov,
    SubscribeCovProperty,
    DeviceCommunicationControl,
    ReinitializeDevice,
    DeleteObject,
    CreateObject,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerRpcRequest {
    pub schema_version: u16,
    /// Unique per APDU request; also used as the IPC response correlation ID.
    pub rpc_id: String,
    pub invoke_id: u8,
    pub transport: BacnetServerRpcTransport,
    /// Canonical peer endpoint captured by C (`IPv4`, `bip://network/IPv4:port`, or `mstp://network/mac`), never a principal.
    pub source: String,
    /// UDP port for a direct IP peer; zero when the routed peer key embeds its transport address.
    pub source_port: u16,
    pub station_generation: u64,
    pub worker_epoch: u64,
    /// Remaining processing budget at the time the request crosses IPC.
    pub deadline_budget_ms: u32,
    pub service: BacnetServerRpcService,
    /// Strictly decoded BACnet service fields. Contains no principal or authority.
    pub decoded_request: Value,
}

impl std::fmt::Debug for BacnetServerRpcRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut decoded_request = self.decoded_request.clone();
        if let Some(Value::String(secret)) = decoded_request.get_mut("password") {
            secret.zeroize();
            *secret = "[REDACTED]".to_owned();
        }
        formatter
            .debug_struct("BacnetServerRpcRequest")
            .field("schema_version", &self.schema_version)
            .field("rpc_id", &self.rpc_id)
            .field("invoke_id", &self.invoke_id)
            .field("transport", &self.transport)
            .field("source", &self.source)
            .field("source_port", &self.source_port)
            .field("station_generation", &self.station_generation)
            .field("worker_epoch", &self.worker_epoch)
            .field("deadline_budget_ms", &self.deadline_budget_ms)
            .field("service", &self.service)
            .field("decoded_request", &decoded_request)
            .finish()
    }
}

impl Drop for BacnetServerRpcRequest {
    fn drop(&mut self) {
        if let Some(Value::String(secret)) = self.decoded_request.get_mut("password") {
            secret.zeroize();
        }
    }
}

impl BacnetServerRpcRequest {
    /// Stable peer identity for audit and subscription correlation.
    /// MS/TP has no UDP port, so keep its canonical network/MAC key intact.
    pub fn peer_id(&self) -> String {
        match self.transport {
            BacnetServerRpcTransport::BacnetIp if self.source_port == 0 => {
                self.source.clone()
            }
            BacnetServerRpcTransport::BacnetIp => {
                format!("{}:{}", self.source, self.source_port)
            }
            BacnetServerRpcTransport::BacnetMstp => self.source.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), BacnetServerRpcError> {
        if self.schema_version != BACNET_SERVER_RPC_SCHEMA_VERSION {
            return Err(BacnetServerRpcError::UnsupportedSchema);
        }
        if !valid_uuid(&self.rpc_id) {
            return Err(BacnetServerRpcError::InvalidRpcId);
        }
        let valid_source = self.source.len() <= BACNET_SERVER_RPC_MAX_SOURCE_BYTES
            && match self.transport {
                BacnetServerRpcTransport::BacnetIp => {
                    (self.source_port != 0
                        && self.source.parse::<std::net::IpAddr>().is_ok())
                        || (self.source_port == 0 && valid_routed_ip_source(&self.source))
                }
                BacnetServerRpcTransport::BacnetMstp => {
                    self.source_port == 0 && valid_mstp_source(&self.source)
                }
            };
        if !valid_source {
            return Err(BacnetServerRpcError::InvalidTransportSource);
        }
        if self.station_generation == 0 || self.worker_epoch == 0 {
            return Err(BacnetServerRpcError::InvalidFence);
        }
        if self.deadline_budget_ms == 0
            || self.deadline_budget_ms > BACNET_SERVER_RPC_MAX_DEADLINE_MS
        {
            return Err(BacnetServerRpcError::InvalidDeadline);
        }
        let object = self
            .decoded_request
            .as_object()
            .ok_or(BacnetServerRpcError::InvalidDecodedRequest)?;
        if object.keys().any(|key| {
            matches!(
                key.as_str(),
                "principal"
                    | "principal_id"
                    | "role"
                    | "permissions"
                    | "lease"
                    | "lease_id"
                    | "authority"
                    | "authority_token"
                    | "generation"
                    | "worker_epoch"
            )
        }) {
            return Err(BacnetServerRpcError::UntrustedAuthorityField);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetServerRpcOutcome {
    Ack {
        encoded_value: Value,
    },
    Error {
        error_class: u8,
        error_code: u16,
    },
    /// CreateObject has a service-specific Error payload carrying the
    /// one-based failed initial-value element (zero for request-level errors).
    CreateObjectError {
        error_class: u8,
        error_code: u16,
        first_failed_element_number: u32,
    },
    WritePropertyMultipleError {
        error_class: u8,
        error_code: u16,
        object_type: u16,
        object_instance: u32,
        property_id: u32,
        array_index: Option<u32>,
    },
    Reject {
        reason: u8,
    },
    Abort {
        reason: u8,
    },
    /// BACnet DCC fully disabled: standard requires silence for all services
    /// except DeviceCommunicationControl and ReinitializeDevice.
    Silence,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerRpcResponse {
    pub schema_version: u16,
    pub rpc_id: String,
    pub invoke_id: u8,
    pub service: BacnetServerRpcService,
    pub station_generation: u64,
    pub worker_epoch: u64,
    pub outcome: BacnetServerRpcOutcome,
}

impl BacnetServerRpcResponse {
    /// Prevent late, replayed or cross-service responses from being encoded as APDUs.
    pub fn validate_for(
        &self,
        request: &BacnetServerRpcRequest,
    ) -> Result<(), BacnetServerRpcError> {
        if self.schema_version != BACNET_SERVER_RPC_SCHEMA_VERSION {
            return Err(BacnetServerRpcError::UnsupportedSchema);
        }
        if self.rpc_id != request.rpc_id
            || self.invoke_id != request.invoke_id
            || self.service != request.service
        {
            return Err(BacnetServerRpcError::CorrelationMismatch);
        }
        if self.station_generation != request.station_generation
            || self.worker_epoch != request.worker_epoch
        {
            return Err(BacnetServerRpcError::StaleResponseFence);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetServerRpcError {
    UnsupportedSchema,
    InvalidRpcId,
    InvalidTransportSource,
    InvalidFence,
    InvalidDeadline,
    InvalidDecodedRequest,
    UntrustedAuthorityField,
    CorrelationMismatch,
    StaleResponseFence,
}

fn valid_routed_ip_source(value: &str) -> bool {
    let Some(endpoint) = value.strip_prefix("bip://") else {
        return false;
    };
    let Some((network, peer)) = endpoint.split_once('/') else {
        return false;
    };
    let Ok(network) = network.parse::<u16>() else {
        return false;
    };
    let Some((address, port)) = peer.rsplit_once(':') else {
        return false;
    };
    if address.parse::<std::net::Ipv4Addr>().is_err() {
        return false;
    }
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    (1..=65_534).contains(&network) && port != 0
}

fn valid_mstp_source(value: &str) -> bool {
    let Some(endpoint) = value.strip_prefix("mstp://") else {
        return false;
    };
    let Some((network, mac)) = endpoint.split_once('/') else {
        return false;
    };
    if network.is_empty() || mac.is_empty() || mac.contains('/') {
        return false;
    }
    let Ok(network) = network.parse::<u16>() else {
        return false;
    };
    let Ok(mac) = mac.parse::<u8>() else {
        return false;
    };
    (1..=65_534).contains(&network) && mac <= 127
}

fn valid_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    value.bytes().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request() -> BacnetServerRpcRequest {
        BacnetServerRpcRequest {
            schema_version: 1,
            rpc_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4".into(),
            invoke_id: 17,
            transport: BacnetServerRpcTransport::BacnetIp,
            source: "192.0.2.10".into(),
            source_port: 47808,
            station_generation: 9,
            worker_epoch: 4,
            deadline_budget_ms: 1500,
            service: BacnetServerRpcService::WriteProperty,
            decoded_request: json!({"object":{"object_type":2,"instance":7},"property_id":85,"value":{"real":21.5}}),
        }
    }

    #[test]
    fn validates_request_and_round_trips_all_transport_and_fence_fields() {
        let request = request();
        request.validate().unwrap();
        let decoded: BacnetServerRpcRequest =
            serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn accepts_routed_bacnet_ip_source_with_network_and_embedded_udp_port() {
        let mut request = request();
        request.source = "bip://2001/192.0.2.10:47808".to_owned();
        request.source_port = 0;
        request.validate().unwrap();
        assert_eq!(request.peer_id(), "bip://2001/192.0.2.10:47808");
        for source in [
            "bip://0/192.0.2.10:47808",
            "bip://65535/192.0.2.10:47808",
            "bip://2001/not-an-ip:47808",
            "bip://2001/192.0.2.10:0",
        ] {
            request.source = source.to_owned();
            assert_eq!(
                request.validate(),
                Err(BacnetServerRpcError::InvalidTransportSource)
            );
        }
    }

    #[test]
    fn peer_identity_keeps_mstp_network_and_mac_without_fake_port() {
        let mut request = request();
        assert_eq!(request.peer_id(), "192.0.2.10:47808");
        request.transport = BacnetServerRpcTransport::BacnetMstp;
        request.source = "mstp://2001/42".to_owned();
        request.source_port = 0;
        assert_eq!(request.peer_id(), "mstp://2001/42");
    }

    #[test]
    fn accepts_canonical_mstp_source_without_udp_port() {
        let mut request = request();
        request.transport = BacnetServerRpcTransport::BacnetMstp;
        request.source = "mstp://2001/42".to_owned();
        request.source_port = 0;
        request.validate().unwrap();
    }

    #[test]
    fn rejects_invalid_mstp_network_mac_and_udp_port() {
        let mut request = request();
        request.transport = BacnetServerRpcTransport::BacnetMstp;
        request.source_port = 0;
        for source in [
            "mstp://0/42",
            "mstp://65535/42",
            "mstp://2001/128",
            "mstp://2001/-1",
            "mstp://2001/42/extra",
            "2001:42",
        ] {
            request.source = source.to_owned();
            assert_eq!(
                request.validate(),
                Err(BacnetServerRpcError::InvalidTransportSource),
                "source {source}"
            );
        }
        request.source = "mstp://2001/42".to_owned();
        request.source_port = 47808;
        assert_eq!(
            request.validate(),
            Err(BacnetServerRpcError::InvalidTransportSource)
        );
    }

    #[test]
    fn create_object_error_round_trips_failed_initial_value_number() {
        let outcome = BacnetServerRpcOutcome::CreateObjectError {
            error_class: 2,
            error_code: 9,
            first_failed_element_number: 2,
        };
        let encoded = serde_json::to_vec(&outcome).unwrap();
        let decoded: BacnetServerRpcOutcome = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, outcome);
    }

    #[test]
    fn rejects_authority_smuggled_inside_worker_payload() {
        let mut request = request();
        request.decoded_request["principal_id"] = json!("operator-admin");
        assert_eq!(
            request.validate(),
            Err(BacnetServerRpcError::UntrustedAuthorityField)
        );
    }

    #[test]
    fn response_must_match_invoke_service_rpc_generation_and_epoch() {
        let request = request();
        let response = BacnetServerRpcResponse {
            schema_version: 1,
            rpc_id: request.rpc_id.clone(),
            invoke_id: request.invoke_id,
            service: request.service,
            station_generation: request.station_generation,
            worker_epoch: request.worker_epoch,
            outcome: BacnetServerRpcOutcome::Ack {
                encoded_value: json!({"value":21.5}),
            },
        };
        response.validate_for(&request).unwrap();

        let mut stale = response.clone();
        stale.worker_epoch += 1;
        assert_eq!(
            stale.validate_for(&request),
            Err(BacnetServerRpcError::StaleResponseFence)
        );

        let mut wrong_invoke = response;
        wrong_invoke.invoke_id += 1;
        assert_eq!(
            wrong_invoke.validate_for(&request),
            Err(BacnetServerRpcError::CorrelationMismatch)
        );
    }

    #[test]
    fn rejects_zero_or_excessive_deadline_and_invalid_source() {
        let mut request = request();
        request.deadline_budget_ms = 0;
        assert_eq!(
            request.validate(),
            Err(BacnetServerRpcError::InvalidDeadline)
        );
        request.deadline_budget_ms = BACNET_SERVER_RPC_MAX_DEADLINE_MS + 1;
        assert_eq!(
            request.validate(),
            Err(BacnetServerRpcError::InvalidDeadline)
        );
        request.deadline_budget_ms = 100;
        request.source_port = 0;
        assert_eq!(
            request.validate(),
            Err(BacnetServerRpcError::InvalidTransportSource)
        );
        request.source_port = 47808;
        request.source = "bacnet-peer.example".to_owned();
        assert_eq!(
            request.validate(),
            Err(BacnetServerRpcError::InvalidTransportSource)
        );
        request.source = "192.0.2.10:47808".to_owned();
        assert_eq!(
            request.validate(),
            Err(BacnetServerRpcError::InvalidTransportSource)
        );
        request.source = "2001:db8::10".to_owned();
        request.validate().unwrap();
    }
}
