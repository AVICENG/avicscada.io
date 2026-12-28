//! Station-scoped BACnet/IP peer grants.
//!
//! A configured source IP is a network-peer selector, not proof of a human
//! identity. Grants are bound to one Station generation and one live Worker
//! lease epoch, expire, and carry explicit service/object scopes. The caller
//! must load this snapshot from trusted Station configuration and persist any
//! replacement/revocation before publishing it to the dispatcher.

use crate::bacnet_server_rpc::{BacnetServerRpcRequest, BacnetServerRpcService};
use crate::worker_ingress::TrustedWorkerIngressBinding;
use avic_engineering_core::bacnet_server_write::BacnetWritePrincipal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::IpAddr;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPeerObjectScope {
    pub object_type: u16,
    pub instance: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPeerGrant {
    /// Stable configured peer label for audit; never supplied by the APDU.
    pub peer_id: String,
    /// Canonical IP address. UDP source ports are intentionally not identities.
    pub source_ip: IpAddr,
    pub principal_id: String,
    pub station_id: String,
    pub station_generation: u64,
    pub lease_epoch: u64,
    /// Absolute monotonic timestamp from the Station clock domain.
    pub expires_at_ms: u64,
    pub allowed_services: Vec<BacnetServerRpcService>,
    /// Empty means no object-scoped operation is permitted.
    pub allowed_objects: Vec<BacnetPeerObjectScope>,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetPeerRegistryError {
    InvalidPeerId,
    InvalidPrincipal,
    InvalidStation,
    InvalidFence,
    InvalidExpiry,
    DuplicateSourceIp,
    DuplicatePeerId,
    InvalidSourceIp,
    UnknownPeer,
    Revoked,
    Expired,
    StationMismatch,
    GenerationMismatch,
    LeaseEpochMismatch,
    WorkerEpochMismatch,
    ServiceDenied,
    ObjectScopeDenied,
    InvalidObjectPayload,
    UnresolvedObjectTarget,
}

/// Immutable authorization snapshot. Replace it atomically only after the
/// authoritative Station configuration/audit transaction has committed.
#[derive(Clone, Debug, Default)]
pub struct BacnetPeerRegistry {
    peers: BTreeMap<IpAddr, BacnetPeerGrant>,
}

impl BacnetPeerRegistry {
    pub fn grants(&self) -> Vec<BacnetPeerGrant> {
        self.peers.values().cloned().collect()
    }

    pub fn from_grants(grants: Vec<BacnetPeerGrant>) -> Result<Self, BacnetPeerRegistryError> {
        let mut peers = BTreeMap::new();
        let mut peer_ids = std::collections::BTreeSet::new();
        for grant in grants {
            if grant.peer_id.trim().is_empty() {
                return Err(BacnetPeerRegistryError::InvalidPeerId);
            }
            if grant.principal_id.trim().is_empty() {
                return Err(BacnetPeerRegistryError::InvalidPrincipal);
            }
            if grant.station_id.trim().is_empty() {
                return Err(BacnetPeerRegistryError::InvalidStation);
            }
            if grant.station_generation == 0 || grant.lease_epoch == 0 {
                return Err(BacnetPeerRegistryError::InvalidFence);
            }
            if grant.expires_at_ms == 0 {
                return Err(BacnetPeerRegistryError::InvalidExpiry);
            }
            if !peer_ids.insert(grant.peer_id.clone()) {
                return Err(BacnetPeerRegistryError::DuplicatePeerId);
            }
            if peers.insert(grant.source_ip, grant).is_some() {
                return Err(BacnetPeerRegistryError::DuplicateSourceIp);
            }
        }
        Ok(Self { peers })
    }

    /// Resolve a network peer only after the caller supplies the current
    /// Station fence and the epoch read from TrustedWorkerIngressBinding.
    /// Request-supplied source/generation/epoch values are checked, never used
    /// as the source of trusted authority.
    pub fn resolve_principal(
        &self,
        request: &BacnetServerRpcRequest,
        station_id: &str,
        station_generation: u64,
        trusted_worker_epoch: u64,
        now_ms: u64,
    ) -> Result<BacnetWritePrincipal, BacnetPeerRegistryError> {
        if request.station_generation != station_generation {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if request.worker_epoch != trusted_worker_epoch {
            return Err(BacnetPeerRegistryError::WorkerEpochMismatch);
        }
        let source_ip = request
            .source
            .parse::<IpAddr>()
            .map_err(|_| BacnetPeerRegistryError::InvalidSourceIp)?;
        let grant = self
            .peers
            .get(&source_ip)
            .ok_or(BacnetPeerRegistryError::UnknownPeer)?;
        self.validate_grant(
            grant,
            station_id,
            station_generation,
            trusted_worker_epoch,
            now_ms,
        )?;
        Ok(BacnetWritePrincipal {
            principal_id: grant.principal_id.clone(),
            station_id: grant.station_id.clone(),
            expected_station_generation: grant.station_generation,
            lease_epoch: grant.lease_epoch,
        })
    }

    /// Resolve using only the sealed Supervisor binding for Station identity,
    /// artifact generation and Worker lease epoch. The request contributes only
    /// the observed remote IP and is checked against those trusted fences.
    pub fn resolve_from_binding(
        &self,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        now_ms: u64,
    ) -> Result<BacnetWritePrincipal, BacnetPeerRegistryError> {
        self.resolve_principal(
            request,
            binding.station_id(),
            binding.generation(),
            binding.epoch(),
            now_ms,
        )
    }

    /// Authorize one confirmed service and, when applicable, its exact object.
    /// Call this for every request even after principal resolution; resolution
    /// alone never grants service or object access.
    pub fn authorize_request(
        &self,
        principal: &BacnetWritePrincipal,
        request: &BacnetServerRpcRequest,
        object: Option<(u16, u32)>,
        now_ms: u64,
    ) -> Result<(), BacnetPeerRegistryError> {
        let source_ip = request
            .source
            .parse::<IpAddr>()
            .map_err(|_| BacnetPeerRegistryError::InvalidSourceIp)?;
        let grant = self
            .peers
            .get(&source_ip)
            .ok_or(BacnetPeerRegistryError::UnknownPeer)?;
        if grant.principal_id != principal.principal_id || grant.station_id != principal.station_id
        {
            return Err(BacnetPeerRegistryError::StationMismatch);
        }
        if grant.station_generation != principal.expected_station_generation {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if grant.lease_epoch != principal.lease_epoch {
            return Err(BacnetPeerRegistryError::LeaseEpochMismatch);
        }
        self.validate_grant(
            grant,
            &principal.station_id,
            principal.expected_station_generation,
            principal.lease_epoch,
            now_ms,
        )?;
        if !grant.allowed_services.contains(&request.service) {
            return Err(BacnetPeerRegistryError::ServiceDenied);
        }
        match object {
            None if grant.allowed_objects.is_empty() => Ok(()),
            Some((object_type, instance))
                if grant.allowed_objects.iter().any(|scope| {
                    scope.object_type == object_type && scope.instance == instance
                }) =>
            {
                Ok(())
            }
            _ => Err(BacnetPeerRegistryError::ObjectScopeDenied),
        }
    }

    /// Re-check the active Worker lease at authorization time. This is the
    /// callback suitable for the dispatcher's peer-authorizer closure; it does
    /// not trust the principal's epoch as its own authority source.
    pub fn authorize_request_from_binding(
        &self,
        principal: &BacnetWritePrincipal,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        object: Option<(u16, u32)>,
        now_ms: u64,
    ) -> Result<(), BacnetPeerRegistryError> {
        if !binding.lease_is_live_at(now_ms) {
            return Err(BacnetPeerRegistryError::Expired);
        }
        if binding.station_id() != principal.station_id {
            return Err(BacnetPeerRegistryError::StationMismatch);
        }
        if binding.generation() != principal.expected_station_generation {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if binding.epoch() != principal.lease_epoch {
            return Err(BacnetPeerRegistryError::LeaseEpochMismatch);
        }
        if request.station_generation != binding.generation() {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if request.worker_epoch != binding.epoch() {
            return Err(BacnetPeerRegistryError::WorkerEpochMismatch);
        }
        self.authorize_request(principal, request, object, now_ms)
    }

    /// Decode the complete target-object set from the canonical server RPC
    /// payload. Unknown or malformed object-bearing payloads fail closed.
    pub fn request_objects(
        request: &BacnetServerRpcRequest,
    ) -> Result<
        Vec<avic_engineering_core::bacnet_server_contract::BacnetObjectId>,
        BacnetPeerRegistryError,
    > {
        use avic_engineering_core::bacnet_server_contract::BacnetObjectId;
        use serde::Deserialize;

        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct SingleObject {
            object: BacnetObjectId,
            property_id: Option<u32>,
            array_index: Option<u32>,
            #[serde(default)]
            value: serde_json::Value,
            priority: Option<u8>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct MonitoredObject {
            monitored_object: BacnetObjectId,
            #[serde(default)]
            monitored_property: Option<serde_json::Value>,
            #[serde(default)]
            confirmed_notifications: Option<bool>,
            #[serde(default)]
            lifetime_seconds: Option<u32>,
            #[serde(default)]
            cov_increment: Option<f32>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct CreateObject {
            object_type: u16,
            requested_instance: Option<u32>,
            #[serde(default)]
            initial_values: Vec<serde_json::Value>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct ReadRange {
            object_type: u16,
            object_instance: u32,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct ObjectList {
            specifications: Vec<ReadSpecification>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct ReadSpecification {
            object: BacnetObjectId,
            properties: Vec<serde_json::Value>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct WriteList {
            writes: Vec<WriteItem>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct WriteItem {
            object: BacnetObjectId,
            property_id: u32,
            array_index: Option<u32>,
            value: serde_json::Value,
            priority: Option<u8>,
        }
        #[derive(Deserialize)]
        #[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
        #[allow(dead_code)]
        enum FileRequest {
            Stream { object: BacnetObjectId },
            Record { object: BacnetObjectId },
        }

        let payload = request.decoded_request.clone();
        let one = |value: Result<SingleObject, _>| {
            value
                .map(|v| vec![v.object])
                .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)
        };
        match request.service {
            BacnetServerRpcService::ReadProperty
            | BacnetServerRpcService::WriteProperty
            | BacnetServerRpcService::DeleteObject => one(serde_json::from_value(payload)),
            BacnetServerRpcService::SubscribeCov | BacnetServerRpcService::SubscribeCovProperty => {
                serde_json::from_value::<MonitoredObject>(payload)
                    .map(|v| vec![v.monitored_object])
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)
            }
            BacnetServerRpcService::ReadPropertyMultiple => {
                let value: ObjectList = serde_json::from_value(payload)
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)?;
                if value.specifications.is_empty() {
                    return Err(BacnetPeerRegistryError::InvalidObjectPayload);
                }
                Ok(value.specifications.into_iter().map(|x| x.object).collect())
            }
            BacnetServerRpcService::WritePropertyMultiple => {
                let value: WriteList = serde_json::from_value(payload)
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)?;
                if value.writes.is_empty() {
                    return Err(BacnetPeerRegistryError::InvalidObjectPayload);
                }
                Ok(value.writes.into_iter().map(|x| x.object).collect())
            }
            BacnetServerRpcService::AtomicReadFile | BacnetServerRpcService::AtomicWriteFile => {
                serde_json::from_value::<FileRequest>(payload)
                    .map(|v| match v {
                        FileRequest::Stream { object, .. } | FileRequest::Record { object, .. } => {
                            vec![object]
                        }
                    })
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)
            }
            BacnetServerRpcService::CreateObject => {
                let value: CreateObject = serde_json::from_value(payload)
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)?;
                let instance = value
                    .requested_instance
                    .ok_or(BacnetPeerRegistryError::UnresolvedObjectTarget)?;
                let object = BacnetObjectId {
                    object_type: value.object_type,
                    instance,
                };
                object
                    .validate()
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)?;
                Ok(vec![object])
            }
            // ReadRange payload is the history-buffer identity, and device
            // management services target the local Server device, not a
            // remotely scoped object. The service grant still applies.
            BacnetServerRpcService::ReadRange => {
                let value: ReadRange = serde_json::from_value(payload)
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)?;
                let object = BacnetObjectId {
                    object_type: value.object_type,
                    instance: value.object_instance,
                };
                object
                    .validate()
                    .map_err(|_| BacnetPeerRegistryError::InvalidObjectPayload)?;
                Ok(vec![object])
            }
            BacnetServerRpcService::DeviceCommunicationControl
            | BacnetServerRpcService::ReinitializeDevice => Ok(Vec::new()),
        }
    }

    /// Re-authorize using the complete decoded target set. Callers should use
    /// this adapter in the dispatcher's binding-aware authorization stage.
    pub fn authorize_decoded_request_from_binding(
        &self,
        principal: &BacnetWritePrincipal,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        now_ms: u64,
    ) -> Result<(), BacnetPeerRegistryError> {
        let objects = Self::request_objects(request)?;
        self.authorize_objects_from_binding(principal, request, binding, &objects, now_ms)
    }

    /// Authorize every object named by a confirmed-service request.
    ///
    /// The caller must decode the service-specific payload into the complete
    /// target set (including every RPM/WPM element) before calling this method.
    /// An empty set is accepted only for a grant with no object scopes; it is
    /// never interpreted as a wildcard. Partial authorization is impossible:
    /// one out-of-scope target rejects the entire request.
    pub fn authorize_objects(
        &self,
        principal: &BacnetWritePrincipal,
        request: &BacnetServerRpcRequest,
        objects: &[avic_engineering_core::bacnet_server_contract::BacnetObjectId],
        now_ms: u64,
    ) -> Result<(), BacnetPeerRegistryError> {
        let source_ip = request
            .source
            .parse::<IpAddr>()
            .map_err(|_| BacnetPeerRegistryError::InvalidSourceIp)?;
        let grant = self
            .peers
            .get(&source_ip)
            .ok_or(BacnetPeerRegistryError::UnknownPeer)?;
        if grant.principal_id != principal.principal_id || grant.station_id != principal.station_id
        {
            return Err(BacnetPeerRegistryError::StationMismatch);
        }
        if grant.station_generation != principal.expected_station_generation {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if grant.lease_epoch != principal.lease_epoch {
            return Err(BacnetPeerRegistryError::LeaseEpochMismatch);
        }
        self.validate_grant(
            grant,
            &principal.station_id,
            principal.expected_station_generation,
            principal.lease_epoch,
            now_ms,
        )?;
        if !grant.allowed_services.contains(&request.service) {
            return Err(BacnetPeerRegistryError::ServiceDenied);
        }
        if objects.is_empty() {
            return if grant.allowed_objects.is_empty() {
                Ok(())
            } else {
                Err(BacnetPeerRegistryError::ObjectScopeDenied)
            };
        }
        for object in objects {
            if object.validate().is_err()
                || !grant.allowed_objects.iter().any(|scope| {
                    scope.object_type == object.object_type && scope.instance == object.instance
                })
            {
                return Err(BacnetPeerRegistryError::ObjectScopeDenied);
            }
        }
        Ok(())
    }

    /// Binding-aware form for use directly from the dispatcher callback.
    /// The lease and all fencing values are rechecked before the full object
    /// set is authorized.
    pub fn authorize_objects_from_binding(
        &self,
        principal: &BacnetWritePrincipal,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        objects: &[avic_engineering_core::bacnet_server_contract::BacnetObjectId],
        now_ms: u64,
    ) -> Result<(), BacnetPeerRegistryError> {
        if !binding.lease_is_live_at(now_ms) {
            return Err(BacnetPeerRegistryError::Expired);
        }
        if binding.station_id() != principal.station_id {
            return Err(BacnetPeerRegistryError::StationMismatch);
        }
        if binding.generation() != principal.expected_station_generation {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if binding.epoch() != principal.lease_epoch {
            return Err(BacnetPeerRegistryError::LeaseEpochMismatch);
        }
        if request.station_generation != binding.generation() {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if request.worker_epoch != binding.epoch() {
            return Err(BacnetPeerRegistryError::WorkerEpochMismatch);
        }
        self.authorize_objects(principal, request, objects, now_ms)
    }

    /// Authorize a service-level grant that deliberately has no per-object
    /// restriction. This is suitable only for BACnet services whose request
    /// does not identify a target object (for example Who-Is); object-bearing
    /// services must use authorize_request_from_binding with an exact object.
    pub fn authorize_service_from_binding(
        &self,
        principal: &BacnetWritePrincipal,
        request: &BacnetServerRpcRequest,
        binding: &TrustedWorkerIngressBinding,
        now_ms: u64,
    ) -> Result<(), BacnetPeerRegistryError> {
        self.authorize_request_from_binding(principal, request, binding, None, now_ms)
    }

    fn validate_grant(
        &self,
        grant: &BacnetPeerGrant,
        station_id: &str,
        station_generation: u64,
        lease_epoch: u64,
        now_ms: u64,
    ) -> Result<(), BacnetPeerRegistryError> {
        if grant.revoked {
            return Err(BacnetPeerRegistryError::Revoked);
        }
        if now_ms >= grant.expires_at_ms {
            return Err(BacnetPeerRegistryError::Expired);
        }
        if grant.station_id != station_id {
            return Err(BacnetPeerRegistryError::StationMismatch);
        }
        if grant.station_generation != station_generation {
            return Err(BacnetPeerRegistryError::GenerationMismatch);
        }
        if grant.lease_epoch != lease_epoch {
            return Err(BacnetPeerRegistryError::LeaseEpochMismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bacnet_server_rpc::{BacnetServerRpcTransport, BACNET_SERVER_RPC_SCHEMA_VERSION};
    use serde_json::json;

    fn grant() -> BacnetPeerGrant {
        BacnetPeerGrant {
            peer_id: "ahu-east".into(),
            source_ip: "192.0.2.10".parse().unwrap(),
            principal_id: "peer:ahu-east".into(),
            station_id: "station-a".into(),
            station_generation: 7,
            lease_epoch: 3,
            expires_at_ms: 10_000,
            allowed_services: vec![BacnetServerRpcService::ReadProperty],
            allowed_objects: vec![BacnetPeerObjectScope {
                object_type: 0,
                instance: 1,
            }],
            revoked: false,
        }
    }

    fn request() -> BacnetServerRpcRequest {
        BacnetServerRpcRequest {
            schema_version: BACNET_SERVER_RPC_SCHEMA_VERSION,
            rpc_id: "f7e6b0f1-2f7e-4c4b-9e32-73f9a1b2c3d4".into(),
            invoke_id: 1,
            transport: BacnetServerRpcTransport::BacnetIp,
            source: "192.0.2.10".into(),
            source_port: 49_001,
            station_generation: 7,
            worker_epoch: 3,
            deadline_budget_ms: 1_000,
            service: BacnetServerRpcService::ReadProperty,
            decoded_request: json!({}),
        }
    }

    #[test]
    fn rejects_duplicate_stable_peer_ids_even_when_source_ips_differ() {
        let first = grant();
        let mut second = grant();
        second.source_ip = "192.0.2.11".parse().unwrap();
        second.principal_id = "peer:another-address".into();
        assert_eq!(
            BacnetPeerRegistry::from_grants(vec![first, second]).err(),
            Some(BacnetPeerRegistryError::DuplicatePeerId)
        );
    }

    #[test]
    fn resolves_configured_peer_without_treating_udp_port_as_identity() {
        let registry = BacnetPeerRegistry::from_grants(vec![grant()]).unwrap();
        let principal = registry
            .resolve_principal(&request(), "station-a", 7, 3, 100)
            .unwrap();
        assert_eq!(principal.principal_id, "peer:ahu-east");
        let mut second = request();
        second.source_port = 60_000;
        assert!(registry
            .resolve_principal(&second, "station-a", 7, 3, 100)
            .is_ok());
    }

    #[test]
    fn rejects_unknown_expired_revoked_and_stale_peers() {
        let registry = BacnetPeerRegistry::from_grants(vec![grant()]).unwrap();
        assert_eq!(
            registry.resolve_principal(&request(), "station-a", 8, 3, 100),
            Err(BacnetPeerRegistryError::GenerationMismatch)
        );
        assert_eq!(
            registry.resolve_principal(&request(), "station-a", 7, 4, 100),
            Err(BacnetPeerRegistryError::WorkerEpochMismatch)
        );
        assert_eq!(
            registry.resolve_principal(&request(), "station-a", 7, 3, 10_000),
            Err(BacnetPeerRegistryError::Expired)
        );
        let mut unknown = request();
        unknown.source = "192.0.2.99".into();
        assert_eq!(
            registry.resolve_principal(&unknown, "station-a", 7, 3, 100),
            Err(BacnetPeerRegistryError::UnknownPeer)
        );
        let mut revoked = grant();
        revoked.revoked = true;
        let revoked = BacnetPeerRegistry::from_grants(vec![revoked]).unwrap();
        assert_eq!(
            revoked.resolve_principal(&request(), "station-a", 7, 3, 100),
            Err(BacnetPeerRegistryError::Revoked)
        );
    }

    #[test]
    fn enforces_service_and_exact_object_scope() {
        let registry = BacnetPeerRegistry::from_grants(vec![grant()]).unwrap();
        let principal = registry
            .resolve_principal(&request(), "station-a", 7, 3, 100)
            .unwrap();
        assert!(registry
            .authorize_request(&principal, &request(), Some((0, 1)), 100)
            .is_ok());
        assert_eq!(
            registry.authorize_request(&principal, &request(), Some((0, 2)), 100),
            Err(BacnetPeerRegistryError::ObjectScopeDenied)
        );
        let mut denied = request();
        denied.service = BacnetServerRpcService::WriteProperty;
        assert_eq!(
            registry.authorize_request(&principal, &denied, Some((0, 1)), 100),
            Err(BacnetPeerRegistryError::ServiceDenied)
        );
    }

    #[test]
    fn rejects_peer_principal_substitution_before_station_command_authority() {
        let registry = BacnetPeerRegistry::from_grants(vec![grant()]).unwrap();
        let mut substituted = registry
            .resolve_principal(&request(), "station-a", 7, 3, 100)
            .unwrap();
        // The source IP selects a configured peer grant; it is not permission
        // to replace the grant's principal with an engineer or another peer.
        substituted.principal_id = "integration-admin".to_owned();
        assert_eq!(
            registry.authorize_request(&substituted, &request(), Some((0, 1)), 100),
            Err(BacnetPeerRegistryError::StationMismatch)
        );
    }

    #[test]
    fn allows_write_only_when_peer_grant_is_bound_to_the_lease_principal() {
        let mut configured = grant();
        configured.principal_id = "integration-admin".into();
        configured.allowed_services = vec![BacnetServerRpcService::WriteProperty];
        let registry = BacnetPeerRegistry::from_grants(vec![configured]).unwrap();
        let mut write = request();
        write.service = BacnetServerRpcService::WriteProperty;
        let principal = registry
            .resolve_principal(&write, "station-a", 7, 3, 100)
            .unwrap();
        assert_eq!(principal.principal_id, "integration-admin");
        assert!(registry
            .authorize_request(&principal, &write, Some((0, 1)), 100)
            .is_ok());
    }

    #[test]
    fn extracts_every_object_from_rpm_and_wpm_payloads() {
        let mut rpm = request();
        rpm.service = BacnetServerRpcService::ReadPropertyMultiple;
        rpm.decoded_request = json!({
            "specifications": [
                {"object": {"object_type": 0, "instance": 1}, "properties": [{"property_id": 85, "array_index": null}]},
                {"object": {"object_type": 2, "instance": 7}, "properties": [{"property_id": 77, "array_index": null}]}
            ]
        });
        let rpm_objects = BacnetPeerRegistry::request_objects(&rpm).unwrap();
        assert_eq!(rpm_objects.len(), 2);
        assert_eq!(rpm_objects[0].object_type, 0);
        assert_eq!(rpm_objects[0].instance, 1);
        assert_eq!(rpm_objects[1].object_type, 2);
        assert_eq!(rpm_objects[1].instance, 7);

        let mut wpm = request();
        wpm.service = BacnetServerRpcService::WritePropertyMultiple;
        wpm.decoded_request = json!({
            "writes": [
                {"object": {"object_type": 0, "instance": 1}, "property_id": 85, "array_index": null, "value": {"kind": "unsigned", "value": 1}, "priority": null},
                {"object": {"object_type": 2, "instance": 7}, "property_id": 85, "array_index": null, "value": {"kind": "unsigned", "value": 2}, "priority": null}
            ]
        });
        let wpm_objects = BacnetPeerRegistry::request_objects(&wpm).unwrap();
        assert_eq!(wpm_objects.len(), 2);
        assert_eq!(wpm_objects[0].instance, 1);
        assert_eq!(wpm_objects[1].instance, 7);
    }

    #[test]
    fn extracts_single_property_targets_without_rejecting_service_fields() {
        let mut read = request();
        read.decoded_request = json!({
            "object": {"object_type": 1, "instance": 90},
            "property_id": 85,
            "array_index": null
        });
        assert_eq!(
            BacnetPeerRegistry::request_objects(&read).unwrap(),
            vec![
                avic_engineering_core::bacnet_server_contract::BacnetObjectId {
                    object_type: 1,
                    instance: 90
                }
            ]
        );

        let mut write = request();
        write.service = BacnetServerRpcService::WriteProperty;
        write.decoded_request = json!({
            "object": {"object_type": 1, "instance": 90},
            "property_id": 85,
            "array_index": null,
            "value": {"kind": "real", "value": 42.5},
            "priority": 16
        });
        assert_eq!(
            BacnetPeerRegistry::request_objects(&write).unwrap(),
            vec![
                avic_engineering_core::bacnet_server_contract::BacnetObjectId {
                    object_type: 1,
                    instance: 90
                }
            ]
        );
    }

    #[test]
    fn rejects_unknown_fields_in_peer_scope_payloads() {
        let mut read = request();
        read.decoded_request = json!({
            "object": {"object_type": 0, "instance": 1},
            "principal_id": "forged"
        });
        assert_eq!(
            BacnetPeerRegistry::request_objects(&read),
            Err(BacnetPeerRegistryError::InvalidObjectPayload)
        );

        let mut rpm = request();
        rpm.service = BacnetServerRpcService::ReadPropertyMultiple;
        rpm.decoded_request = json!({
            "specifications": [
                {"object": {"object_type": 0, "instance": 1}, "unexpected": true}
            ]
        });
        assert_eq!(
            BacnetPeerRegistry::request_objects(&rpm),
            Err(BacnetPeerRegistryError::InvalidObjectPayload)
        );
    }

    #[test]
    fn rejects_empty_rpm_and_wpm_instead_of_treating_them_as_service_only() {
        let mut rpm = request();
        rpm.service = BacnetServerRpcService::ReadPropertyMultiple;
        rpm.decoded_request = json!({"specifications": []});
        assert_eq!(
            BacnetPeerRegistry::request_objects(&rpm),
            Err(BacnetPeerRegistryError::InvalidObjectPayload)
        );

        let mut wpm = request();
        wpm.service = BacnetServerRpcService::WritePropertyMultiple;
        wpm.decoded_request = json!({"writes": []});
        assert_eq!(
            BacnetPeerRegistry::request_objects(&wpm),
            Err(BacnetPeerRegistryError::InvalidObjectPayload)
        );
    }

    #[test]
    fn rejects_entire_rpm_when_any_object_is_outside_peer_scope() {
        let mut configured = grant();
        configured.allowed_services = vec![BacnetServerRpcService::ReadPropertyMultiple];
        let registry = BacnetPeerRegistry::from_grants(vec![configured]).unwrap();
        let mut rpm = request();
        rpm.service = BacnetServerRpcService::ReadPropertyMultiple;
        rpm.decoded_request = json!({
            "specifications": [
                {"object": {"object_type": 0, "instance": 1}, "properties": [{"property_id": 85, "array_index": null}]},
                {"object": {"object_type": 0, "instance": 2}, "properties": [{"property_id": 85, "array_index": null}]}
            ]
        });
        let principal = registry
            .resolve_principal(&rpm, "station-a", 7, 3, 100)
            .unwrap();
        let objects = BacnetPeerRegistry::request_objects(&rpm).unwrap();
        assert_eq!(objects.len(), 2);
        assert_eq!(
            registry.authorize_objects(&principal, &rpm, &objects, 100),
            Err(BacnetPeerRegistryError::ObjectScopeDenied)
        );
    }

    #[test]
    fn rejects_malformed_or_unresolved_object_payloads() {
        let mut malformed = request();
        malformed.decoded_request = json!({"object": {"object_type": 0}});
        assert_eq!(
            BacnetPeerRegistry::request_objects(&malformed),
            Err(BacnetPeerRegistryError::InvalidObjectPayload)
        );

        let mut create = request();
        create.service = BacnetServerRpcService::CreateObject;
        create.decoded_request = json!({
            "object_type": 6,
            "requested_instance": null,
            "initial_values": []
        });
        assert_eq!(
            BacnetPeerRegistry::request_objects(&create),
            Err(BacnetPeerRegistryError::UnresolvedObjectTarget)
        );
    }

    #[test]
    fn rejects_duplicate_source_ip() {
        let mut second_peer = grant();
        // Keep the source IP duplicated while making the stable peer identity
        // distinct, so this test reaches the source-address uniqueness guard.
        second_peer.peer_id = "peer-b".into();
        assert_eq!(
            BacnetPeerRegistry::from_grants(vec![grant(), second_peer]).unwrap_err(),
            BacnetPeerRegistryError::DuplicateSourceIp
        );
    }
}
