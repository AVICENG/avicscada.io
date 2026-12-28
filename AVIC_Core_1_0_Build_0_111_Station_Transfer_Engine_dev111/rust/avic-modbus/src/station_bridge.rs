//! Single Station-owned Modbus bridge.
//!
//! Niagara client proxy values enter the canonical Station point image here.
//! Server writes are resolved against the signed Station point map and handed
//! to the Station command-admission interface; wire addresses never select a
//! physical output or bypass Station authorization.

use std::collections::BTreeMap;

use crate::runtime::{ClientProxyConfig, ProxyRuntime};
use crate::server::{ServerDeviceMemory, ServerMemoryError};
use crate::server_points::{index_server_points, validate_writable_server_point_collisions, ServerPointBinding, ServerPointError, ServerPointKind, ServerPointValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointQuality { Good, Stale, Fault }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationPointImage {
    pub point_id: u64,
    pub value: Option<Vec<u8>>,
    pub quality: PointQuality,
    pub revision: u64,
    pub source: PointValueSource,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointValueSource { ModbusClient, StationServer, StationCommand }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeError {
    DuplicateStationPoint(u64),
    DuplicateProxy(u64),
    UnknownProxy(u64),
    UnknownPoint(u64),
    UnknownServerDevice(u64),
    ProxyNotRunning,
    ProxyReadFailed(String),
    InvalidWriteFunction(u8),
    InvalidWritePayload,
    NoWritableStationBinding { function_code: u8, address: u32 },
    AmbiguousStationBinding { function_code: u8, address: u32 },
    StationAdmission(String),
    ServerPoint(ServerPointError),
    ServerMemory(ServerMemoryError),
}

impl From<ServerPointError> for BridgeError {
    fn from(value: ServerPointError) -> Self { Self::ServerPoint(value) }
}
impl From<ServerMemoryError> for BridgeError {
    fn from(value: ServerMemoryError) -> Self { Self::ServerMemory(value) }
}

impl BridgeError {
    /// Modbus exception mapping for Station-owned command admission.
    /// Invalid payloads are rejected as Illegal Data Value, unresolved point
    /// mappings as Illegal Data Address, and failed Station execution as
    /// Server Device Failure (never acknowledged as a successful write).
    pub const fn modbus_exception_code(&self) -> u8 {
        match self {
            Self::InvalidWriteFunction(_) => 1,
            Self::NoWritableStationBinding { .. } | Self::AmbiguousStationBinding { .. }
            | Self::UnknownPoint(_) | Self::UnknownServerDevice(_) => 2,
            Self::InvalidWritePayload => 3,
            Self::StationAdmission(_) | Self::ProxyReadFailed(_) | Self::ProxyNotRunning => 4,
            Self::DuplicateStationPoint(_) | Self::DuplicateProxy(_) | Self::UnknownProxy(_)
            | Self::ServerPoint(_) | Self::ServerMemory(_) => 4,
        }
    }
}

/// The only path for a Modbus server write to reach a physical Station output.
/// Implementations must perform LEASE -> ARB -> VALID admission and audit the
/// accepted/rejected command before dispatching it to the owning driver.
pub trait StationCommandAdmission {
    fn admit_and_execute(&mut self, station_point_id: u64, value: &[u8]) -> Result<(), String>;

    /// A multi-point Modbus write is one Station transaction. The default
    /// supports a single point only; adapters must override this method to
    /// provide atomic validation, arbitration, execution and audit for batches.
    fn admit_and_execute_batch(&mut self, commands: &[(u64, Vec<u8>)]) -> Result<(), String> {
        if commands.len() != 1 { return Err("atomic Station point batch admission is not configured".to_owned()); }
        self.admit_and_execute(commands[0].0, &commands[0].1)
    }

    /// FC23 is one atomic Station operation: execute the complete write set,
    /// then return the requested holding-register readback from that same
    /// committed Station transaction. Default behavior is fail-closed; an
    /// adapter must implement this rather than composing a write and stale read.
    fn admit_write_read_batch(
        &mut self,
        _commands: &[(u64, Vec<u8>)],
        _read_address: u32,
        _read_quantity: u16,
    ) -> Result<Vec<u8>, String> {
        Err("atomic Station FC23 write/read admission is not configured".to_owned())
    }

    /// FC22 must read, mask and commit against the current Station value in
    /// one serialized command; a Modbus server register cache is not authority.
    fn admit_mask_write(
        &mut self,
        _station_point_id: u64,
        _and_mask: u16,
        _or_mask: u16,
    ) -> Result<(), String> {
        Err("atomic Station FC22 mask-write admission is not configured".to_owned())
    }

    /// File-record writes are one compound Station command. Implementations
    /// must validate and commit the full batch atomically with audit; default
    /// behavior is fail-closed until the Station file-object manager is wired.
    fn admit_file_record_writes(&mut self, _writes: &[(u16, u16, Vec<u8>)]) -> Result<(), String> {
        Err("Station file-record write admission is not configured".to_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientProxyBinding {
    pub station_point_id: u64,
    pub proxy: ProxyRuntime,
}

pub struct StationModbusBridge {
    client_proxies: BTreeMap<u64, ClientProxyBinding>,
    server_points: BTreeMap<u64, ServerPointBinding>,
    point_images: BTreeMap<u64, StationPointImage>,
    server_memory: BTreeMap<u64, ServerDeviceMemory>,
    revision: u64,
}

impl StationModbusBridge {
    pub fn new(server_points: &[ServerPointBinding]) -> Result<Self, BridgeError> {
        validate_writable_server_point_collisions(server_points).map_err(BridgeError::ServerPoint)?;
        let indexed = index_server_points(server_points)
            .map_err(BridgeError::DuplicateStationPoint)?;
        let mut point_images = BTreeMap::new();
        for id in indexed.keys() {
            point_images.insert(*id, StationPointImage {
                point_id: *id, value: None, quality: PointQuality::Stale,
                revision: 0, source: PointValueSource::StationServer, error: None,
            });
        }
        Ok(Self { client_proxies: BTreeMap::new(), server_points: indexed,
            point_images, server_memory: BTreeMap::new(), revision: 0 })
    }

    /// Resolve Niagara BModbusNetwork's shared long/float byte-order
    /// properties into each numeric server point binding.
    pub fn apply_server_network_data_order(
        &mut self, order: &crate::profiles::ModbusDataOrderConfig,
    ) {
        for binding in self.server_points.values_mut() {
            if let ServerPointKind::Numeric { data_type, .. } = binding.kind {
                binding.byte_order = order.for_data_type(data_type);
            }
        }
    }

    pub fn attach_server_memory(&mut self, device_id: u64, memory: ServerDeviceMemory) {
        self.server_memory.insert(device_id, memory);
    }

    pub fn server_memory(&self, device_id: u64) -> Option<&ServerDeviceMemory> {
        self.server_memory.get(&device_id)
    }

    pub fn server_memory_mut(&mut self, device_id: u64) -> Option<&mut ServerDeviceMemory> {
        self.server_memory.get_mut(&device_id)
    }

    /// Register a client-side point already created by the canonical Station
    /// model. Modbus proxy registration is not allowed to invent Station IDs.
    pub fn register_station_client_point(
        &mut self, station_point_id: u64,
    ) -> Result<(), BridgeError> {
        if self.point_images.contains_key(&station_point_id) {
            return Err(BridgeError::DuplicateStationPoint(station_point_id));
        }
        self.point_images.insert(station_point_id, StationPointImage {
            point_id: station_point_id, value: None, quality: PointQuality::Stale,
            revision: 0, source: PointValueSource::ModbusClient, error: None,
        });
        Ok(())
    }

    pub fn register_client_proxy(
        &mut self, proxy_id: u64, station_point_id: u64, config: ClientProxyConfig,
    ) -> Result<(), BridgeError> {
        if self.client_proxies.contains_key(&proxy_id) { return Err(BridgeError::DuplicateProxy(proxy_id)); }
        if !self.point_images.contains_key(&station_point_id) {
            return Err(BridgeError::UnknownPoint(station_point_id));
        }
        self.client_proxies.insert(proxy_id, ClientProxyBinding {
            station_point_id, proxy: ProxyRuntime::new(config),
        });
        Ok(())
    }

    /// Niagara BModbusClientPoint.started(): register writable-address
    /// ownership against the parent device before the proxy is polled.
    pub fn start_client_proxy(
        &mut self, proxy_id: u64, device: &mut crate::runtime::ClientDeviceRuntime,
    ) -> Result<(), BridgeError> {
        let (point_id, config_fault) = {
            let binding = self.client_proxies.get_mut(&proxy_id)
                .ok_or(BridgeError::UnknownProxy(proxy_id))?;
            binding.proxy.start(&mut device.writable_addresses);
            (binding.station_point_id, binding.proxy.config_fault || binding.proxy.writable_collision)
        };
        let image = self.point_images.get_mut(&point_id).ok_or(BridgeError::UnknownPoint(point_id))?;
        image.quality = if config_fault { PointQuality::Fault } else { PointQuality::Stale };
        image.error = config_fault.then(|| "Niagara writable address collision or invalid proxy configuration".to_owned());
        Ok(())
    }

    /// Niagara subscription chooses device PollGroup or individual point poll
    /// from the current device span table.
    pub fn subscribe_client_proxy(
        &mut self, proxy_id: u64, device: &crate::runtime::ClientDeviceRuntime,
    ) -> Result<(), BridgeError> {
        let binding = self.client_proxies.get_mut(&proxy_id)
            .ok_or(BridgeError::UnknownProxy(proxy_id))?;
        binding.proxy.subscribe(&device.poll_spans);
        Ok(())
    }

    /// Niagara BModbusClientProxyExt.changed(dataAddress): replace the
    /// canonical address/config, retire old writable ownership, revalidate the
    /// new address, and rebuild the current PollGroup subscription if subscribed.
    pub fn update_client_proxy_config(
        &mut self,
        proxy_id: u64,
        config: crate::runtime::ClientProxyConfig,
        device: &mut crate::runtime::ClientDeviceRuntime,
    ) -> Result<(), BridgeError> {
        let (point_id, faulted) = {
            let binding = self.client_proxies.get_mut(&proxy_id)
                .ok_or(BridgeError::UnknownProxy(proxy_id))?;
            let was_running = binding.proxy.state == crate::runtime::ProxyRunState::Running;
            let was_subscribed = binding.proxy.subscribed;
            if was_running {
                binding.proxy.stop(&mut device.writable_addresses);
            }
            binding.proxy.config = config;
            binding.proxy.stale = true;
            binding.proxy.config_fault = !binding.proxy.config.valid_address;
            binding.proxy.writable_collision = false;
            if was_running {
                binding.proxy.start(&mut device.writable_addresses);
                if was_subscribed {
                    binding.proxy.subscribe(&device.poll_spans);
                }
            }
            let faulted = binding.proxy.config_fault || binding.proxy.writable_collision;
            // Niagara readReset() runs only for a valid new address. A faulted
            // address edit keeps the last value but marks its quality Fault.
            if !faulted {
                binding.proxy.last_value = None;
                binding.proxy.read_error = None;
            }
            (binding.station_point_id, faulted)
        };
        let image = self.point_images.get_mut(&point_id)
            .ok_or(BridgeError::UnknownPoint(point_id))?;
        if !faulted {
            image.value = None;
        }
        image.quality = if faulted { PointQuality::Fault } else { PointQuality::Stale };
        image.error = faulted.then(|| {
            "Niagara Modbus ProxyExt address invalid or writable collision".to_owned()
        });
        Ok(())
    }

    /// Niagara stopped()/unsubscribed(): release writable ownership and clear
    /// the cached poll-group assignment.
    pub fn stop_client_proxy(
        &mut self, proxy_id: u64, device: &mut crate::runtime::ClientDeviceRuntime,
    ) -> Result<(), BridgeError> {
        let point_id = {
            let binding = self.client_proxies.get_mut(&proxy_id)
                .ok_or(BridgeError::UnknownProxy(proxy_id))?;
            binding.proxy.stop(&mut device.writable_addresses);
            binding.station_point_id
        };
        let image = self.point_images.get_mut(&point_id).ok_or(BridgeError::UnknownPoint(point_id))?;
        image.quality = PointQuality::Stale;
        image.error = None;
        Ok(())
    }

    /// Re-evaluate the PollGroup key after an address, register width, or
    /// device poll-span configuration change.
    pub fn rebuild_client_proxy_subscription(
        &mut self, proxy_id: u64, device: &crate::runtime::ClientDeviceRuntime,
    ) -> Result<(), BridgeError> {
        let binding = self.client_proxies.get_mut(&proxy_id)
            .ok_or(BridgeError::UnknownProxy(proxy_id))?;
        crate::runtime::rebuild_proxy_subscription(&mut binding.proxy, &device.poll_spans);
        Ok(())
    }

    /// Niagara BModbusClientDevice.updateProxyPointSubscriptions():
    /// re-evaluate every child Modbus ProxyExt after device base-address or
    /// Device Poll Config changes. Returns the number of visited child proxies.
    pub fn rebuild_all_client_proxy_subscriptions(
        &mut self,
        device: &crate::runtime::ClientDeviceRuntime,
    ) -> Result<usize, BridgeError> {
        let proxy_ids: Vec<u64> = self.client_proxies.keys().copied().collect();
        for proxy_id in &proxy_ids {
            self.rebuild_client_proxy_subscription(*proxy_id, device)?;
        }
        Ok(proxy_ids.len())
    }

    /// Read-only canonical ProxyExt configuration for individual point polling.
    /// The transport cannot substitute a caller-provided address or poll a proxy
    /// that belongs to a configured device PollGroup.
    pub fn client_proxy_poll_config(
        &self, proxy_id: u64,
    ) -> Result<ClientProxyConfig, BridgeError> {
        let proxy = &self.client_proxies.get(&proxy_id)
            .ok_or(BridgeError::UnknownProxy(proxy_id))?.proxy;
        if proxy.state != crate::runtime::ProxyRunState::Running {
            return Err(BridgeError::ProxyNotRunning);
        }
        if proxy.data_source != crate::runtime::ProxyDataSource::PointPoll {
            return Err(BridgeError::ProxyReadFailed(
                "ProxyExt is assigned to a device PollGroup".to_owned(),
            ));
        }
        Ok(proxy.config.clone())
    }

    /// Enumerate the live ProxyExt members of one Device Poll Config span.
    /// The ordered map keeps the fallback dispatch deterministic across reloads.
    pub fn client_proxy_ids_for_poll_span(&self, span_index: usize) -> Vec<u64> {
        self.client_proxies.iter()
            .filter_map(|(proxy_id, binding)| {
                let proxy = &binding.proxy;
                (proxy.state == crate::runtime::ProxyRunState::Running
                    && proxy.subscribed
                    && !proxy.config_fault
                    && proxy.last_poll_span == Some(span_index))
                    .then_some(*proxy_id)
            })
            .collect()
    }

    /// Niagara ReadAllUnsubscribedProxies fallback. Unlike the ordinary
    /// individual-poll accessor, this deliberately permits DevicePoll members,
    /// but only when the caller proves the exact active span membership.
    /// Address/type/width still come from the canonical Station ProxyExt.
    pub fn client_proxy_unsubscribed_poll_config(
        &self, proxy_id: u64, span_index: usize,
    ) -> Result<ClientProxyConfig, BridgeError> {
        let proxy = &self.client_proxies.get(&proxy_id)
            .ok_or(BridgeError::UnknownProxy(proxy_id))?.proxy;
        if proxy.state != crate::runtime::ProxyRunState::Running {
            return Err(BridgeError::ProxyNotRunning);
        }
        if !proxy.subscribed || proxy.last_poll_span != Some(span_index)
            || proxy.config_fault || !proxy.config.valid_address || proxy.config.register_count == 0 {
            return Err(BridgeError::ProxyReadFailed(
                "ProxyExt is not an eligible member of the detached PollGroup".to_owned(),
            ));
        }
        Ok(proxy.config.clone())
    }

    pub fn client_proxy_mut(&mut self, proxy_id: u64) -> Result<&mut ProxyRuntime, BridgeError> {
        self.client_proxies.get_mut(&proxy_id).map(|entry| &mut entry.proxy)
            .ok_or(BridgeError::UnknownProxy(proxy_id))
    }

    /// Successful client point poll -> proxy decode buffer -> canonical Station
    /// point image. A failed poll marks quality Fault and never publishes stale
    /// bytes as a new value.
    pub fn complete_client_point_poll(
        &mut self, proxy_id: u64, response: Result<Vec<u8>, String>,
    ) -> Result<(), BridgeError> {
        let binding = self.client_proxies.get_mut(&proxy_id)
            .ok_or(BridgeError::UnknownProxy(proxy_id))?;
        if binding.proxy.state != crate::runtime::ProxyRunState::Running {
            return Err(BridgeError::ProxyNotRunning);
        }
        binding.proxy.accept_point_poll(response);
        let image = self.point_images.get_mut(&binding.station_point_id)
            .ok_or(BridgeError::UnknownPoint(binding.station_point_id))?;
        if let Some(error) = binding.proxy.read_error.clone() {
            image.quality = PointQuality::Fault;
            image.error = Some(error.clone());
            return Err(BridgeError::ProxyReadFailed(error));
        }
        if let Some(value) = binding.proxy.last_value.clone() {
            self.revision = self.revision.saturating_add(1);
            image.value = Some(value);
            image.quality = PointQuality::Good;
            image.revision = self.revision;
            image.source = PointValueSource::ModbusClient;
            image.error = None;
            Ok(())
        } else {
            image.quality = PointQuality::Stale;
            Err(BridgeError::ProxyReadFailed("poll completed without a value".into()))
        }
    }

    /// Complete one Niagara device-level poll group and fan its byte buffer
    /// out to every subscribed client proxy assigned to that span. Device
    /// health and point quality are updated in the same Station transition;
    /// a failed group never republishes the previous successful buffer.
    pub fn complete_client_device_poll(
        &mut self,
        device: &mut crate::runtime::ClientDeviceRuntime,
        span_index: usize,
        response: Result<Vec<u8>, String>,
    ) -> Result<usize, BridgeError> {
        let span = device.poll_spans.get_mut(span_index)
            .ok_or_else(|| BridgeError::ProxyReadFailed(format!("unknown poll span {span_index}")))?;
        match response {
            Ok(bytes) => {
                span.response_bytes = bytes;
                span.last_error = None;
                device.record_success();
            }
            Err(error) => {
                span.last_error = Some(error.clone());
                device.record_failure();
                let mut affected = Vec::new();
                for binding in self.client_proxies.values_mut() {
                    let proxy = &mut binding.proxy;
                    if proxy.subscribed && proxy.last_poll_span == Some(span_index) {
                        proxy.read_error = Some(error.clone());
                        proxy.stale = true;
                        affected.push((binding.station_point_id, error.clone()));
                    }
                }
                for (point_id, message) in affected {
                    if let Some(image) = self.point_images.get_mut(&point_id) {
                        image.quality = PointQuality::Fault;
                        image.error = Some(message);
                    }
                }
                return Err(BridgeError::ProxyReadFailed(error));
            }
        }

        let mut updates = Vec::new();
        for binding in self.client_proxies.values_mut() {
            let proxy = &mut binding.proxy;
            if !proxy.subscribed || proxy.last_poll_span != Some(span_index) {
                continue;
            }
            let accepted = proxy.accept_device_poll(span_index, &device.poll_spans);
            updates.push((
                binding.station_point_id,
                accepted.then(|| proxy.last_value.clone()).flatten(),
                proxy.read_error.clone(),
            ));
        }

        let mut delivered = 0usize;
        for (point_id, value, error) in updates {
            let image = self.point_images.get_mut(&point_id)
                .ok_or(BridgeError::UnknownPoint(point_id))?;
            if let Some(value) = value {
                self.revision = self.revision.saturating_add(1);
                image.value = Some(value);
                image.quality = PointQuality::Good;
                image.revision = self.revision;
                image.source = PointValueSource::ModbusClient;
                image.error = None;
                delivered = delivered.saturating_add(1);
            } else {
                image.quality = if error.is_some() { PointQuality::Fault } else { PointQuality::Stale };
                image.error = error;
            }
        }
        Ok(delivered)
    }

    /// Transport-neutral completion path for both TCP batches and
    /// sequential RTU/ASCII requests. Ordered decoded responses are reassembled
    /// into Niagara's original device poll buffer before proxy fan-out.
    pub fn complete_client_device_poll_responses(
        &mut self,
        device: &mut crate::runtime::ClientDeviceRuntime,
        span_index: usize,
        chunks: &[crate::runtime::ReadChunk],
        responses: &[crate::protocol::DecodedResponse],
        response_buffer_bytes: usize,
    ) -> Result<usize, BridgeError> {
        let buffer = match crate::runtime::assemble_poll_read_responses(
            chunks, responses, response_buffer_bytes,
        ) {
            Ok(buffer) => buffer,
            Err(error) => {
                return self.complete_client_device_poll(
                    device, span_index, Err(error.to_string()),
                );
            }
        };
        self.complete_client_device_poll(device, span_index, Ok(buffer))
    }

    /// Station value -> server memory. The binding comes from the Station model,
    /// not from the Modbus request or an incoming client-supplied address.
    pub fn publish_server_point(
        &mut self, device_id: u64, station_point_id: u64, value: &[u8],
    ) -> Result<(), BridgeError> {
        let binding = *self.server_points.get(&station_point_id)
            .ok_or(BridgeError::UnknownPoint(station_point_id))?;
        let memory = self.server_memory.get_mut(&device_id)
            .ok_or(BridgeError::UnknownServerDevice(device_id))?;
        match binding.kind {
            ServerPointKind::Boolean { .. } => {
                let bit = value.first().copied().unwrap_or(0) != 0;
                binding.station_write_boolean(memory, bit)?;
            }
            ServerPointKind::Numeric { .. } => {
                binding.station_write_numeric_bytes(memory, value)?;
            }
            ServerPointKind::RegisterBit { register, bit_number } => {
                let current = match register {
                    crate::enums::RegisterKind::HoldingRegister => memory.read_holding_registers(binding.data_address, 1)?,
                    crate::enums::RegisterKind::InputRegister => memory.read_input_registers(binding.data_address, 1)?,
                    _ => return Err(BridgeError::InvalidWritePayload),
                };
                if current.len() != 2 { return Err(BridgeError::InvalidWritePayload); }
                let mut word = u16::from_be_bytes([current[0], current[1]]);
                let mask = 1u16 << bit_number;
                if value.first().copied().unwrap_or(0) != 0 { word |= mask; } else { word &= !mask; }
                match register {
                    crate::enums::RegisterKind::HoldingRegister => memory.write_holding_registers(binding.data_address, &word.to_be_bytes())?,
                    crate::enums::RegisterKind::InputRegister => memory.write_input_registers(binding.data_address, &word.to_be_bytes())?,
                    _ => return Err(BridgeError::InvalidWritePayload),
                }
            }
        }
        self.revision = self.revision.saturating_add(1);
        let image = self.point_images.entry(station_point_id).or_insert(StationPointImage {
            point_id: station_point_id, value: None, quality: PointQuality::Stale,
            revision: 0, source: PointValueSource::StationServer, error: None,
        });
        image.value = Some(value.to_vec());
        image.quality = PointQuality::Good;
        image.revision = self.revision;
        image.source = PointValueSource::StationServer;
        image.error = None;
        Ok(())
    }

    pub fn publish_server_point_value(
        &mut self, device_id: u64, station_point_id: u64, value: ServerPointValue,
    ) -> Result<(), BridgeError> {
        let binding = *self.server_points.get(&station_point_id)
            .ok_or(BridgeError::UnknownPoint(station_point_id))?;
        let memory = self.server_memory.get_mut(&device_id)
            .ok_or(BridgeError::UnknownServerDevice(device_id))?;
        let encoded = binding.station_write_value(memory, &value)?;
        self.revision = self.revision.saturating_add(1);
        let image = self.point_images.entry(station_point_id).or_insert(StationPointImage {
            point_id: station_point_id, value: None, quality: PointQuality::Stale,
            revision: 0, source: PointValueSource::StationServer, error: None,
        });
        image.value = Some(encoded);
        image.quality = PointQuality::Good;
        image.revision = self.revision;
        image.source = PointValueSource::StationServer;
        image.error = None;
        Ok(())
    }

    pub fn read_server_point_from_memory(
        &self, memory: &ServerDeviceMemory, station_point_id: u64,
    ) -> Result<ServerPointValue, BridgeError> {
        let binding = self.server_points.get(&station_point_id)
            .ok_or(BridgeError::UnknownPoint(station_point_id))?;
        binding.read(memory).map_err(Into::into)
    }

    pub fn publish_server_point_value_to_memory(
        &mut self, memory: &mut ServerDeviceMemory, station_point_id: u64, value: ServerPointValue,
    ) -> Result<(), BridgeError> {
        let binding = *self.server_points.get(&station_point_id)
            .ok_or(BridgeError::UnknownPoint(station_point_id))?;
        let encoded = binding.station_write_value(memory, &value)?;
        self.revision = self.revision.saturating_add(1);
        let image = self.point_images.entry(station_point_id).or_insert(StationPointImage {
            point_id: station_point_id, value: None, quality: PointQuality::Stale,
            revision: 0, source: PointValueSource::StationServer, error: None,
        });
        image.value = Some(encoded);
        image.quality = PointQuality::Good;
        image.revision = self.revision;
        image.source = PointValueSource::StationServer;
        image.error = None;
        Ok(())
    }

    pub fn publish_server_point_bytes_to_memory(
        &mut self, memory: &mut ServerDeviceMemory, station_point_id: u64, value: &[u8],
    ) -> Result<(), BridgeError> {
        let binding = *self.server_points.get(&station_point_id)
            .ok_or(BridgeError::UnknownPoint(station_point_id))?;
        match binding.kind {
            ServerPointKind::Boolean { .. } => binding.station_write_boolean(memory, value.first().copied().unwrap_or(0) != 0)?,
            ServerPointKind::Numeric { .. } => binding.station_write_numeric_bytes(memory, value)?,
            ServerPointKind::RegisterBit { register, bit_number } => {
                let current = match register {
                    crate::enums::RegisterKind::HoldingRegister => memory.read_holding_registers(binding.data_address, 1)?,
                    crate::enums::RegisterKind::InputRegister => memory.read_input_registers(binding.data_address, 1)?,
                    _ => return Err(BridgeError::InvalidWritePayload),
                };
                if current.len() != 2 { return Err(BridgeError::InvalidWritePayload); }
                let mut word = u16::from_be_bytes([current[0], current[1]]);
                let mask = 1u16 << bit_number;
                if value.first().copied().unwrap_or(0) != 0 { word |= mask; } else { word &= !mask; }
                match register {
                    crate::enums::RegisterKind::HoldingRegister => memory.write_holding_registers(binding.data_address, &word.to_be_bytes())?,
                    crate::enums::RegisterKind::InputRegister => memory.write_input_registers(binding.data_address, &word.to_be_bytes())?,
                    _ => return Err(BridgeError::InvalidWritePayload),
                }
            }
        }
        self.revision = self.revision.saturating_add(1);
        let image = self.point_images.entry(station_point_id).or_insert(StationPointImage {
            point_id: station_point_id, value: None, quality: PointQuality::Stale,
            revision: 0, source: PointValueSource::StationServer, error: None,
        });
        image.value = Some(value.to_vec());
        image.quality = PointQuality::Good;
        image.revision = self.revision;
        image.source = PointValueSource::StationServer;
        image.error = None;
        Ok(())
    }

    pub fn point_image(&self, station_point_id: u64) -> Option<&StationPointImage> {
        self.point_images.get(&station_point_id)
    }

    /// Decode FC05/06/15/16 write intent, resolve it only through the Station
    /// server bindings, then delegate to Station's admission gate. No direct
    /// server-memory mutation occurs on a remote write.
    /// Niagara Modbus FC23: validate the entire writable holding-register
    /// range against Station ProxyExt bindings, then ask Station to execute
    /// writes and return readback atomically. No local server-memory mutation
    /// or stale pre-write read is used as a substitute for Station readback.
    pub fn admit_server_write_read(
        &self,
        write_address: u32,
        write_quantity: u16,
        write_data: &[u8],
        read_address: u32,
        read_quantity: u16,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<Vec<u8>, BridgeError> {
        if write_quantity == 0 || write_quantity > 121
            || read_quantity == 0 || read_quantity > 125
            || write_data.len() != usize::from(write_quantity) * 2
            || write_address.checked_add(u32::from(write_quantity)).map_or(true, |end| end > 65_536)
            || read_address.checked_add(u32::from(read_quantity)).map_or(true, |end| end > 65_536)
        {
            return Err(BridgeError::InvalidWritePayload);
        }

        let end = write_address + u32::from(write_quantity);
        let mut cursor = write_address;
        let mut commands: Vec<(u64, Vec<u8>)> = Vec::new();
        while cursor < end {
            let matches: Vec<_> = self.server_points.values().filter(|point| {
                point.enabled && point.data_address == cursor
                    && matches!(point.kind, ServerPointKind::Numeric {
                        register: crate::enums::RegisterKind::HoldingRegister, ..
                    })
            }).collect();
            let point = match matches.as_slice() {
                [] => return Err(BridgeError::NoWritableStationBinding {
                    function_code: 23, address: cursor,
                }),
                [point] => *point,
                _ => return Err(BridgeError::AmbiguousStationBinding {
                    function_code: 23, address: cursor,
                }),
            };
            let width = u32::from(point.register_quantity());
            let point_end = cursor.checked_add(width).ok_or(BridgeError::InvalidWritePayload)?;
            if width == 0 || point_end > end {
                return Err(BridgeError::InvalidWritePayload);
            }
            let first = usize::try_from(cursor - write_address)
                .map_err(|_| BridgeError::InvalidWritePayload)? * 2;
            let last = first.checked_add(width as usize * 2)
                .ok_or(BridgeError::InvalidWritePayload)?;
            let value = write_data.get(first..last)
                .ok_or(BridgeError::InvalidWritePayload)?.to_vec();
            commands.push((point.station_point_id, value));
            cursor = point_end;
        }
        if commands.is_empty() { return Err(BridgeError::InvalidWritePayload); }

        let readback = admission.admit_write_read_batch(
            &commands, read_address, read_quantity,
        ).map_err(BridgeError::StationAdmission)?;
        let expected = usize::from(read_quantity) * 2;
        if readback.len() != expected {
            return Err(BridgeError::InvalidWritePayload);
        }
        Ok(readback)
    }

    /// Niagara FC22 Mask Write Register. Resolve the one-register Station
    /// binding and delegate read/modify/write to the Station transaction owner.
    pub fn admit_server_mask_write(
        &self,
        address: u32,
        and_mask: u16,
        or_mask: u16,
        admission: &mut impl StationCommandAdmission,
    ) -> Result<(), BridgeError> {
        let matches: Vec<_> = self.server_points.values().filter(|point| {
            point.enabled && point.data_address == address
                && matches!(point.kind, ServerPointKind::Numeric {
                    register: crate::enums::RegisterKind::HoldingRegister, ..
                })
                && point.register_quantity() == 1
        }).collect();
        let point = match matches.as_slice() {
            [] => return Err(BridgeError::NoWritableStationBinding {
                function_code: 22, address,
            }),
            [point] => *point,
            _ => return Err(BridgeError::AmbiguousStationBinding {
                function_code: 22, address,
            }),
        };
        admission.admit_mask_write(point.station_point_id, and_mask, or_mask)
            .map_err(BridgeError::StationAdmission)
    }

    pub fn admit_server_write(
        &self, function_code: u8, address: u32, quantity: u16, data: &[u8],
        admission: &mut impl StationCommandAdmission,
    ) -> Result<u64, BridgeError> {
        // Validate the complete PDU before invoking admission: a malformed or
        // partially mapped multi-write must never execute a prefix of points.
        let expected_bytes = match function_code {
            5 if quantity == 1 => 2,
            6 if quantity == 1 => 2,
            22 if quantity == 1 => 2,
            15 if quantity > 0 && quantity <= 1968 => usize::from(quantity).div_ceil(8),
            16 if quantity > 0 && quantity <= 123 => usize::from(quantity) * 2,
            5 | 6 | 15 | 16 | 22 => return Err(BridgeError::InvalidWritePayload),
            other => return Err(BridgeError::InvalidWriteFunction(other)),
        };
        if data.len() != expected_bytes { return Err(BridgeError::InvalidWritePayload); }
        if function_code == 5 && data != [0xff, 0] && data != [0, 0] {
            return Err(BridgeError::InvalidWritePayload);
        }
        let end = address.checked_add(u32::from(quantity)).ok_or(BridgeError::InvalidWritePayload)?;

        let mut plan: Vec<(u32, u64, Vec<u8>)> = Vec::new();
        match function_code {
            5 | 15 => {
                for offset in 0..u32::from(quantity) {
                    let point_address = address + offset;
                    let matches: Vec<_> = self.server_points.values().filter(|point| {
                        point.enabled && point.data_address == point_address
                            && matches!(point.kind, ServerPointKind::Boolean { register: crate::enums::RegisterKind::DiscreteCoil })
                    }).collect();
                    let point = match matches.as_slice() {
                        [] => return Err(BridgeError::NoWritableStationBinding { function_code, address: point_address }),
                        [point] => *point,
                        _ => return Err(BridgeError::AmbiguousStationBinding { function_code, address: point_address }),
                    };
                    let enabled = if function_code == 5 { data == [0xff, 0] }
                        else { (data[(offset as usize) / 8] & (1 << (offset % 8))) != 0 };
                    plan.push((point_address, point.station_point_id, vec![u8::from(enabled)]));
                }
            }
            6 | 16 | 22 => {
                let mut cursor = address;
                while cursor < end {
                    let numeric: Vec<_> = self.server_points.values().filter(|point| {
                        point.enabled && point.data_address == cursor
                            && matches!(point.kind, ServerPointKind::Numeric {
                                register: crate::enums::RegisterKind::HoldingRegister, ..
                            })
                    }).collect();
                    let register_bits: Vec<_> = self.server_points.values().filter(|point| {
                        point.enabled && point.data_address == cursor
                            && matches!(point.kind, ServerPointKind::RegisterBit {
                                register: crate::enums::RegisterKind::HoldingRegister, ..
                            })
                    }).collect();
                    if !numeric.is_empty() && !register_bits.is_empty() {
                        return Err(BridgeError::AmbiguousStationBinding { function_code, address: cursor });
                    }
                    if numeric.len() > 1 {
                        return Err(BridgeError::AmbiguousStationBinding { function_code, address: cursor });
                    }
                    if let Some(point) = numeric.first() {
                        let width = u32::from(point.register_quantity());
                        let point_end = cursor.checked_add(width).ok_or(BridgeError::InvalidWritePayload)?;
                        if point_end > end { return Err(BridgeError::InvalidWritePayload); }
                        let first = ((cursor - address) as usize) * 2;
                        let last = first + (width as usize) * 2;
                        plan.push((cursor, point.station_point_id, data[first..last].to_vec()));
                        cursor = point_end;
                        continue;
                    }
                    if !register_bits.is_empty() {
                        let offset = ((cursor - address) as usize) * 2;
                        let word = u16::from_be_bytes([data[offset], data[offset + 1]]);
                        let mut used_bits = std::collections::BTreeSet::new();
                        for point in register_bits {
                            let ServerPointKind::RegisterBit { bit_number, .. } = point.kind else { continue };
                            if !used_bits.insert(bit_number) {
                                return Err(BridgeError::AmbiguousStationBinding { function_code, address: cursor });
                            }
                            let bit_value = u8::from((word & (1u16 << bit_number)) != 0);
                            plan.push((cursor, point.station_point_id, vec![bit_value]));
                        }
                        cursor += 1;
                        continue;
                    }
                    return Err(BridgeError::NoWritableStationBinding { function_code, address: cursor });
                }
            }
            _ => unreachable!(),
        }
        if plan.is_empty() { return Err(BridgeError::InvalidWritePayload); }
        // No admission occurs until the entire address range and all values
        // have been decoded and checked. Station remains the only executor.
        let first_id = plan[0].1;
        let commands: Vec<(u64, Vec<u8>)> = plan.into_iter()
            .map(|(_, station_point_id, value)| (station_point_id, value)).collect();
        admission.admit_and_execute_batch(&commands)
            .map_err(BridgeError::StationAdmission)?;
        Ok(first_id)
    }
}

