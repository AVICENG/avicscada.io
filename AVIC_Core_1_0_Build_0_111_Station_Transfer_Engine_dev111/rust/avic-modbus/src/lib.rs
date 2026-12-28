//! Native Rust Modbus domain contracts.
//!
//! Behavior-level port of the supplied Niagara Modbus modules. No Java,
//! JVM, Baja runtime, or C Modbus worker is part of this crate.

#![forbid(unsafe_code)]

pub mod address;
pub mod config;
pub mod enums;
pub mod protocol;
pub mod point_data;
pub mod runtime;
pub mod serial_rx;
pub mod profiles;
pub mod server;
pub mod server_points;
pub mod server_network;
pub mod poll_group;
pub mod poll_scheduler;
pub mod transport_runtime;
pub mod station_bridge;
pub mod server_dispatch;
pub mod server_units;
pub mod tcp_server_runtime;
pub mod serial_server_runtime;
pub use serial_server_runtime::{SerialServerNetworkChange, SerialServerStationError, SerialServerStationRuntime};
pub mod serial_server_stream;
pub mod tcp_server_host_adapter;
pub mod tcp_server_host_lifecycle;
pub use tcp_server_host_lifecycle::{TcpServerHostLifecycle, TcpServerHostLifecycleError, TcpServerHostPhase};
pub use tcp_server_host_adapter::{AcceptedTcpPeer, TcpPeerRead, TcpServerHostAdapter, TcpServerHostIoError, TcpServerHostPumpError, TcpServerHostPumpReport};
pub mod tcp_server_sessions;
pub mod tcp_client_sessions;
pub mod tcp_client_host_adapter;
pub use tcp_client_host_adapter::{TcpClientHostAdapter, TcpClientHostIoError, TcpClientSocketRead};
pub mod tcp_client_host_lifecycle;
pub use tcp_client_host_lifecycle::{TcpClientDiscoverPumpReport, TcpClientHostLifecycle, TcpClientLifecycleError, TcpClientLifecyclePhase, TcpClientHostPumpReport};
pub mod tcp_gateway;
pub mod tcp_gateway_host_lifecycle;
pub use tcp_gateway_host_lifecycle::{TcpGatewayHostError, TcpGatewayHostLifecycle, TcpGatewayHostPhase, TcpGatewayHostPumpReport};
pub mod preset;
pub mod exception_status;
pub mod file_manager;
pub mod client_string_record;
pub use client_string_record::{ClientStringRecordError, ClientStringRecordManager, ClientStringRecordManagerError, ClientStringRecordRuntime, ClientStringRecordSnapshot, ClientStringRecordTransportKey, ClientStringRecordWriteIntent};
pub use file_manager::{FileManagerError, FileRecordDescriptor, FileRecordWriteIntent, StationFileManager};
pub mod comm_status;
pub mod diagnostics;
pub mod discovery;
pub use discovery::{plan_discovered_device_import, DiscoveredDevice, DiscoveryError, DiscoveryJob, DiscoveryObservation, DiscoveryPage, DiscoveryPhase, DiscoveryProbeStrategy, DiscoveryRequest};
pub mod serial_client_sessions;
pub mod serial_host_adapter;
pub mod serial_host_lifecycle;
pub use serial_host_lifecycle::{SerialDiscoverPumpReport, SerialPortLifecycle, SerialPortLifecycleError, SerialPortLifecyclePhase, SerialPortPumpError};
pub use serial_host_adapter::{SerialHostAdapter, SerialHostAdapterError, SerialHostPumpReport};
pub mod server_queue;
pub mod tree;
pub mod point_manager;
pub mod device_manager;
pub mod device_properties;
pub mod point_properties;
pub mod network_properties;

pub use address::{AddressClass, AddressError, FlexAddress};
pub use config::{build_ping_request, PingRequestError, effective_client_data_order, MODBUS_NO_ADDRESS_CHECK_CONTEXT, 
    build_optimum_poll_config, ClientDeviceConfig, CommStatus, CommStatusDescription,
    ModbusClientConfig, ModbusConfig, OptimumPollPoint, PingRegisterType, PollConfigEntry,
    PollConfigError, PollConfigTable, PollConfigTransportError, PollFrequency,
};
pub use enums::{AddressFormat, DataByteOrder, DataType, RegisterKind};
pub use protocol::{decode_ascii_response, decode_ascii_write_response, decode_response_payload, decode_rtu_response, decode_rtu_write_response, decode_tcp_response, decode_write_response_payload, DecodedResponse, FileRecordReadRequest, FileRecordWriteRequest, ReadRequest, TransportMode, WireError, WriteReadRequest, WriteRequest};
pub use point_data::{decode_boolean, decode_float, decode_numeric, decode_register_bit, decode_register_dword, decode_register_word, encode_numeric, update_register_bit, register_bit_write_function, encode_string_bytes, pad_string_bytes, extract_numeric_bits, numeric_bits_mask, merge_numeric_bits, merge_enum_bits, normalize_numeric_bits_width, validate_enum_ordinal, NiagaraDataType, NumericValue, PointDataError};
pub use profiles::{
    AsyncSerialDeviceConfig, AsyncSerialNetworkConfig, DeviceDataMode, ModbusDataMode,
    SerialPortConfig, SerialSlaveDeviceConfig, SerialSlaveNetworkConfig, ServerDeviceConfig,
    TcpClientDeviceConfig,
    ModbusDataOrderConfig, TcpClientNetworkConfig, TcpGatewayConfig, TcpSlaveDeviceConfig, TcpSlaveNetworkConfig,
    TcpSocketStatus,
};
pub use server::{PersistedDataError, RegisterRangeEntry, RegisterRangeTable};
pub use serial_rx::{SerialDataMode, SerialRx, SerialRxConfig, SerialRxError};

pub use runtime::{PingHealth, ClientDeviceRuntime, ClientProxyConfig, PollDispatch, PollRegisterKind, PollSpan, ProxyDataSource, ProxyRunState, ProxyRuntime, poll_dispatch, rebuild_proxy_subscription, writable_address_collisions};
pub use runtime::{assemble_poll_read_responses, build_register_read_plan, build_register_read_plan_with_buffer, register_read_buffer_bytes, build_status_read_plan, slice_poll_register_values, slice_poll_status_values, ClientReadError, ClientWireMode, ReadChunk, RegisterReadPlan};
pub use runtime::{numeric_write_operations, boolean_write_operation, classify_write_response, next_numeric_write_operation, proxy_is_writable, WriteCompletion, WriteOperation};

pub use point_data::{encode_string_record_bytes, decode_string_response, trim_string_record_display};

pub use server::{ServerDeviceMemory, ServerFileRecord, ServerMemoryError, ServerPersistedImage};

pub use server_points::{index_server_points, validate_writable_server_point_collisions, ServerPointBinding, ServerPointError, ServerPointKind, ServerPointValue};

pub use server_network::{release_removed_tree_addresses, ServerNetworkError, ServerNetworkPhase, ServerNetworkRuntime, ServerTreeNode};

pub use poll_scheduler::{effective_group_poll_frequency, PollRate, PollSchedulerConfig, PollSchedulerError, StationPollScheduler};

pub use poll_group::{plan_poll_failure, plan_poll_group, plan_poll_group_transport, plan_unsubscribed_proxy_read, plan_unsubscribed_proxy_reads, DevicePollWork, PollGroupAction, PollGroupError, PollGroupItem, PollGroupTransportError, PollGroupTransportPlan};

pub use tcp_client_sessions::{TcpClientConfigChange, TcpClientSessionError, TcpClientSessionManager, TcpClientStationError, TcpClientStationRuntime};
pub use tcp_gateway::{TcpGatewayDeviceHealth, TcpGatewayEndpointError, TcpGatewayError, TcpGatewayRuntime, TcpGatewayStationError, TcpGatewayStationRuntime};
pub use preset::{build_coil_preset_requests, build_coil_preset_requests_for_device, build_float_preset_requests_for_device, build_register_preset_requests, build_register_preset_requests_for_device, PresetAddressState, PresetPlanError, PresetWriteMode};
pub use exception_status::{ExceptionStatusChildFlags, ExceptionStatusChildrenSnapshot, ExceptionStatusError, ExceptionStatusRequest, ExceptionStatusRuntime, ExceptionStatusValue};
pub use comm_status::{CommStatusKind, NiagaraCommStatus};
pub use diagnostics::{DeviceCommunicationCounters, DeviceSpySnapshot, ModbusCommunicationDiagnostics, NetworkCommunicationCounters, NetworkSpySnapshot};
pub use serial_client_sessions::{AsyncSerialClientSession, AsyncSerialClientStationRuntime, AsyncSerialNetworkChange, SerialClientResponse, SerialClientSessionError, SerialClientStationError, SerialPresetBatch, SerialPresetBatchError};
pub use server_queue::{LinkedQueueError, NiagaraLinkedQueue};
pub use tree::{is_legal_parent, ModbusTreeError, ModbusTreeKind, ModbusTreeNode};
pub use transport_runtime::{resolve_serial_data_mode, SerialBusRuntime, TcpClientFrameDecoder, TcpClientRequestError, TcpClientResponseError, TcpClientRuntime, TcpServerConnections, TransportError, TransportPhase};

pub use station_bridge::{BridgeError, ClientProxyBinding, PointQuality, PointValueSource, StationCommandAdmission, StationModbusBridge, StationPointImage};
pub use server_dispatch::{dispatch_server_request, dispatch_server_request_for_unit, ServerDispatchError, ServerDispatchResult};
pub use server_units::{ServerUnitDevice, ServerUnitRegistry, ServerUnitRegistryError};

pub use tcp_server_runtime::{TcpServerPhase, TcpServerRuntime, TcpServerRuntimeError, dispatch_tcp_server_chunk, dispatch_tcp_server_chunk_for_units, encode_tcp_server_response, TcpServerFrameDecoder, TcpServerFrameError, TcpServerRequest, MBAP_HEADER_BYTES, MAX_MBAP_LENGTH, MIN_MBAP_LENGTH};

pub use serial_server_runtime::{dispatch_serial_server_frame, dispatch_serial_server_frame_for_units, SerialServerError, SerialServerResponse};

pub use serial_server_stream::{dispatch_next_serial_frame, dispatch_next_serial_frame_for_units, SerialServerStream, SerialServerStreamConfig, SerialStreamError};

pub use tcp_server_sessions::{TcpServerNetworkChange, TcpServerSessionConfig, TcpServerSessionManager, TcpServerStationRuntime, TcpSessionError};

pub use point_manager::{commit_point_creation_batch, commit_point_removal_batch, commit_point_learn, plan_point_creation_batch, plan_point_learn, AddPointDefaults, ManagedPointKind, PointCreatePlan, PointCreateRequest, PointLearnPlan, PointManagerColumn, PointManagerError, PointManagerKind, PointManagerModel};
pub use device_manager::{commit_device_creation_batch, commit_device_removal_batch, plan_device_creation_batch, DeviceCreatePlan, DeviceCreateRequest, DeviceManagerColumn, DeviceManagerDefaultConfig, DeviceManagerError, DeviceManagerKind, DeviceManagerModel, DeviceTypeDescriptor};

pub use device_properties::{DevicePropertyConfig, DevicePropertyDraft, DevicePropertyError};
pub use point_properties::{PointPropertyDraft, PointPropertyError};
pub use network_properties::{NetworkPropertyConfig, NetworkPropertyDraft, NetworkPropertyError};

