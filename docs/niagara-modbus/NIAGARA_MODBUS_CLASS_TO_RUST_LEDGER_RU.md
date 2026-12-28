# Полный class → Rust ledger Niagara Modbus

Источник: все class-файлы из 11 Modbus JAR в niagara.zip (Niagara 4.7.110.32).
Всего class entries в каталоге: 157. Вложенные/анонимные классы включены.

Это карта назначения каждого скомпилированного Java-класса. Классификация по package/class role — не утверждение, что методовая реализация уже закончена. Каждая строка остаётся незавершённой до проверки полей, методов, defaults, bytecode branches, persistence и Rust tests.

| Niagara class | Target Rust/AVIC component | Completion |
|---|---|---|
| `com.tridium.modbusAsync.BModbusAsyncDevice` | profiles.rs + serial_client_sessions.rs + serial_host_adapter.rs / Async Serial profile | Rust profile/session and shared COM Host pump transferred; platform COM open/config and real-device acceptance pending |
| `com.tridium.modbusAsync.BModbusAsyncDeviceFolder` | async_serial.rs / Async Serial profile | Rust tree.rs parent validation transferred; acceptance pending |
| `com.tridium.modbusAsync.BModbusAsyncNetwork` | profiles.rs + serial_client_sessions.rs + serial_rx.rs + serial_host_lifecycle.rs / Async Serial profile | Rust network `changed()` semantics now compare framing/timing/sniffer/port properties, rebuild only the receive state when framing changes, cancel the affected pending Station transaction, preserve generation fencing, and explicitly signal physical COM reopen to Host when serial-port properties change; platform COM opening/configuration and real-device acceptance pending |
| `com.tridium.modbusAsync.comm.ModbusAsyncRxDriver` | serial_rx.rs + serial_client_sessions.rs + serial_host_adapter.rs / Async Serial RX | Rust byte pump feeds the single Station RX state machine; Niagara network changes now rebuild only the receiver for mode/inter-character/min-frame/sniffer changes, preserve data-order-only partial frames, and keep partial-frame idle separate from request timeout; real-device acceptance pending |
| `com.tridium.modbusAsync.comm.ModbusAsyncSerialComm` | serial_client_sessions.rs + serial_host_adapter.rs / AsyncSerialClientStationRuntime + SerialHostAdapter | Rust Host pump now owns a generic physical COM/tty handle, bounded RX chunks and TX queue, preserves partial UART writes, feeds bytes into the single Station session, expires request timeouts, and defers split PollGroup chunks until the Niagara RX quiet window; `BModbusAsyncNetwork.changed()` now rebuilds receiver state only for framing/port changes, cancels the affected Station operation, and signals Host when physical COM reopen is required; network CRC/LRC plus partial-frame counters stay separate from per-device request/timeout totals; platform COM opening/configuration and real-device acceptance pending |
| `com.tridium.modbusAsync.comm.ModbusAsyncTxDriver` | serial_client_sessions.rs + serial_host_adapter.rs / Async Serial TX | Rust request framing is queued through bounded Host TX with partial-write retention and Station quiet-window gating; real-device acceptance pending |
| `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager$ModbusAsyncModel` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.BModbusDevice` | diagnostics.rs + runtime.rs + serial_client_sessions.rs / ClientDeviceRuntime + DeviceSpySnapshot | Перенесены Java getter totals в неизменяемый Rust `DeviceSpySnapshot`: totalMessages, CRC/LRC/transaction-ID errors и timeouts; serial response CRC/LRC учитываются в счётчиках конкретного устройства, request/timeout counters остаются saturating. Rust Station runtime exposes `spy_snapshot()` / `device_spy_snapshot()` for TCP and serial; final HTML Station status endpoint serialization ещё pending |
| `com.tridium.modbusCore.BModbusNetwork` | diagnostics.rs / NetworkCommunicationCounters + NetworkSpySnapshot | Перенесены Java Spy totals CRC/LRC/transaction-ID и partial RX в `NetworkSpySnapshot`; network counters не копируются в child devices, неизвестный TCP Transaction ID остаётся network-level событием. TCP client, serial client, TCP server и serial server Station runtimes expose `network_spy_snapshot()`; binding to the final Niagara HTML Station status endpoint ещё pending |
| `com.tridium.modbusCore.BModbusNetwork$NameSubscriber` | core.rs / shared runtime service | Log refresh callback only; Station logger integration pending |
| `com.tridium.modbusCore.ModbusErrorCodes` | core.rs / shared runtime service | Rust communication status/error mapping transferred; full Java error catalog pending |
| `com.tridium.modbusCore.ModbusException` | core.rs / shared runtime service | Rust wire/exception response model transferred; acceptance pending |
| `com.tridium.modbusCore.client.BModbusClientDevice` | config.rs + runtime.rs / TCP+serial client device runtime | Rust readRegisters bytecode exposes request chunks plus exact Java response-buffer capacity, preserves 125-(125%group) request cap, ASCII half-cap, final group remainder over-read and spare-group allocation; readStatusRegisters uses 2,000-bit cap (1,000 ASCII); doPing/getPingRequest build FC03/FC04 monitor reads with Long/Float two-register width and device Unit ID; PingHealth preserves Niagara strict pingsFailed > maxFailsUntilDeviceDown threshold and treats only gateway exception 10/11 as ping failures; TCP and async serial Station runtimes queue the monitor request on their existing transaction lanes and settle response/timeout into the same device health state; physical host I/O and Station acceptance pending |
| `com.tridium.modbusCore.client.BModbusClientNetwork` | config.rs + client_runtime.rs | Rust network config, polling groups and batching flags transferred; acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BCommStatus` | config.rs / Poll Config | Rust BCommStatus code/enum mapping transferred; acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry` | config.rs / Poll Config | Rust poll-group entries/planning transferred; acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable` | config.rs / Poll Config | Rust poll config grouping/contiguous planning, replace/append Learn optimum behavior, clear/list/set operations, active vs possible register-family selectors and enabled interval coverage lookup ported; `to_poll_group_items()` materializes the complete Station table into ordered `DevicePollWork` entries; `to_poll_group_transport_plans()` now continues through Niagara poll scheduler and exact Modbus read planners, returning ordered ReadChunk metadata and ready-to-queue ReadRequest PDUs for register and status rows; disabled rows remain explicit Noop plans; invalid addresses fail the whole snapshot; tests cover register grouping, FC02 status reads, disabled rows and invalid-address atomic rejection; Host/Station acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientConfig` | config.rs / Poll Config | Rust client config/address/data contracts transferred; acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientExceptionStatus` | `exception_status.rs`, TCP/Serial Station runtimes | FC07 is now Station-owned per device: queue, exact response dispatch, 16 status bits, 1/2-byte status, last-success/last-failure timestamps, exception/timeout state; periodic PollFrequency scheduling and physical acceptance remain open |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil` | config.rs / Poll Config | Rust FC05/FC15 preset planning transferred; Station command wiring pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoils` | preset.rs + tcp_client_sessions.rs / TcpClientStationRuntime | FC05/FC15 planning is now wired to the Station TCP client; the complete preset operation now checks Niagara PresetAddressState fault/down/disabled gates and resolves the absolute FlexAddress before atomically allocating MBAP transaction IDs; partial queue allocation is rolled back; command-executor authorization/audit and device acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent` | config.rs / Poll Config | Rust base-address/write planning transferred; Niagara property wiring pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$BaseAddressSubscriber` | preset.rs / PresetAddressState | Rust base-address recalculation and device status gating transferred; acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$ModbusClientWriteRequest` | config.rs / Poll Config | Rust WriteRequest lifecycle/echo validation transferred; acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister` | config.rs / Poll Config | Rust FC06/FC16 preset planning transferred; Station command wiring pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters` | preset.rs + tcp_client_sessions.rs / TcpClientStationRuntime | FC06/FC16 planning is now wired to the Station TCP client; word-alignment, full address range and presetMultipleRegisters chunking are applied before atomic MBAP queueing; command-executor authorization/audit and device acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters$ModbusWriteFloatRequest` | preset.rs + tcp_client_sessions.rs / TcpClientStationRuntime | Typed Integer/Long/Float/SignedInteger/UnsignedLong serialization now follows Niagara rounding, saturation, NaN canonicalization and byte-order rules, checks PresetAddressState health/address, then queues FC06/FC16 transaction batches atomically; Station command-executor authorization/audit and device acceptance pending |
| `com.tridium.modbusCore.client.datatypes.BModbusClientStringRecord` | config.rs / Poll Config | Rust string record encoding/padding transferred; acceptance pending |
| `com.tridium.modbusCore.client.enums.BCommStatusEnum` | config.rs + client_runtime.rs | Rust enum ordinals and status mapping transferred; acceptance pending |
| `com.tridium.modbusCore.client.enums.BReplaceExistingEnum` | enums.rs + point_manager.rs / ReplaceExistingMode + PointLearnPlan | Ordinals 0/1 preserved; Rust Learn planner validates all discovered point requests first, then applies Replace Existing vs Append semantics; tree replacement/removal + creation commit as one atomic Station transaction with manager ownership checks; scan/discovery transport job and HTML5 Learn UI remain pending |
| `com.tridium.modbusCore.client.point.BModbusClientBooleanProxyExt` | client_proxy.rs / Station Point Runtime | Rust boolean point codec/runtime/Station bridge transferred; acceptance pending |
| `com.tridium.modbusCore.client.point.BModbusClientEnumBitsProxyExt` | client_proxy.rs / Station Point Runtime | Rust enum-bits codec/runtime transferred; Station tree integration pending |
| `com.tridium.modbusCore.client.point.BModbusClientNumericBitsProxyExt` | client_proxy.rs / Station Point Runtime | Rust numeric-bits codec/runtime transferred; Station tree integration pending |
| `com.tridium.modbusCore.client.point.BModbusClientNumericProxyExt` | client_proxy.rs / Station Point Runtime | Rust numeric codec/runtime and byte-order conversion transferred; acceptance pending |
| `com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt` | client_proxy.rs / Station Point Runtime | Rust tree.rs enforces parent BModbusClientDevice semantics; acceptance pending |
| `com.tridium.modbusCore.client.point.BModbusClientPointFolder` | client_proxy.rs / Station Point Runtime | Rust tree.rs point-folder parent rules transferred; acceptance pending |
| `com.tridium.modbusCore.client.point.BModbusClientPollGroup` | poll_group.rs / Station poll scheduler | Java poll() dispatch preserved; plan_poll_group_transport now joins scheduler actions to exact readRegisters/readStatusRegisters planners and emits ordered ReadChunk metadata plus ready-to-queue ReadRequest PDUs (Unit ID supplied by Station) and Java-sized register buffer; Zero-point device polls now preserve Niagara's empty response-buffer behavior (including the register spare group); zero readGroupSize is routed to the poll-timeout action as Java's divide-by-zero path is caught at the poll-group boundary. Read-property Modbus exceptions now decode as DecodedResponse::Exception instead of transport-fatal WireError, so TCP/serial sessions remain alive and the poll group can mark that poll failed; assemble_poll_read_responses now rebuilds Java-sized poll buffers from ordered decoded chunks, validates response type/length/count and preserves zero-filled spare-group bytes; TCP session now queues a whole poll request batch atomically (rolls back allocated transaction IDs on failure); serial session exposes one-at-a-time batch cursor to respect half-duplex single-pending bus; StationModbusBridge now requires a canonical Station point image before client proxy registration (no auto-created point IDs), and ports proxy start/stop, writable-address ownership, subscription selection and subscription rebuild; start collision faults and stop stale quality are propagated into the Station point image. complete_client_device_poll_responses accepts ordered decoded TCP or RTU/ASCII responses, rebuilds the Niagara poll buffer and fans it out to all subscribed proxies in the span; TcpClientStationRuntime now joins PollGroup planning, atomic TCP request batching, out-of-order MBAP response correlation, timeout batch retirement without socket teardown, Station point fan-out and write echo/timeout handoff; device communication health and Station point quality/revision are updated together; decode/count/type/length failures are routed through the same device-failure transition, and point fan-out refuses unknown Station IDs instead of auto-creating images. Physical socket/COM host pumping and real-device acceptance pending |
| `com.tridium.modbusCore.client.point.BModbusClientProxyExt` | client_proxy.rs / Station Point Runtime | Rust proxy lifecycle/subscriptions/quality bridge transferred; acceptance pending |
| `com.tridium.modbusCore.client.point.BModbusClientRegisterBitProxyExt` | client_proxy.rs / Station Point Runtime | Rust register-bit codec/runtime transferred; acceptance pending |
| `com.tridium.modbusCore.client.point.BModbusClientStringProxyExt` | client_proxy.rs / Station Point Runtime | Rust string encode/decode/padding transferred; acceptance pending |
| `com.tridium.modbusCore.datatypes.BFlexAddress` | address.rs / FlexAddress | Rust FlexAddress parser/formatter transferred; acceptance pending |
| `com.tridium.modbusCore.datatypes.BModbusConfig` | config.rs / shared data contracts | Rust client/server config contracts transferred; acceptance pending |
| `com.tridium.modbusCore.datatypes.BModbusFileRecord` | config.rs / shared data contracts | Rust file-record range/data model transferred; acceptance pending |
| `com.tridium.modbusCore.datatypes.BModbusStringRecord` | config.rs / shared data contracts | Rust fixed-length string record padding transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BAddressFormatEnum` | enums.rs / enum contracts | Rust enum ordinal/tag mapping transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BDataByteOrderEnum` | enums.rs / enum contracts | Rust enum ordinal and Niagara network defaults transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BDataSourceEnum` | enums.rs / enum contracts | Rust enum mapping transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BDataTypeEnum` | enums.rs / enum contracts | Rust enum mapping and numeric codecs transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BDeviceDataModeEnum` | enums.rs / enum contracts | Rust RTU/ASCII/TCP mode mapping transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BModbusDataModeEnum` | enums.rs / enum contracts | Rust RTU/ASCII mode mapping transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BRegisterTypeEnum` | enums.rs / enum contracts | Rust register family mapping transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BRegisterTypesEnum` | enums.rs / enum contracts | Rust register family mapping transferred; acceptance pending |
| `com.tridium.modbusCore.enums.BStatusTypeEnum` | enums.rs / enum contracts | Rust status type mapping transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusFC23Request` | protocol.rs / WriteReadRequest | Full FC23 request model and RTU/ASCII/TCP encoders ported; independent read/write ranges, Niagara wire layout, 125/121 quantity limits, exact write-data length, response sizing and strict read byte-count validation implemented with unit tests |
| `com.tridium.modbusCore.messages.ModbusInputStream` | protocol.rs / message codecs | Rust frame/response decoders transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusMessage` | protocol.rs / message codecs | Rust message codec, response sizing and transaction checks transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusMessageConst` | protocol.rs / message codecs | Rust function-code constants transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusOutputStream` | protocol.rs / message codecs | Rust RTU/ASCII/TCP request encoders transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusReadExceptionStatusRequest` | protocol.rs / message codecs | Rust FC07 RTU/ASCII/TCP request transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusReadExceptionStatusResponse` | protocol.rs / message codecs | Rust FC07 response/status-bit decoder transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusReadFileRequest` | protocol.rs / FileRecordReadRequest | Java constructor and writeRtu/writeAscii/writeTcp/getResponseMsgSize/toResponse bytecode ported: one reference-type-6 subrequest, file number, start record, record length; RTU/ASCII/TCP encoders and strict response reference/byte-count validation; regression tests added; TCP client MBAP session and Station runtime queue FC20 through the shared transaction allocator, validate MBAP protocol/length/transaction policy and Unit ID, apply the original request's strict FC20 decoder and retire the allocator ID only after success; serial Station runtime queues FC20 on the single RTU/ASCII bus lane and decodes CRC/LRC-framed replies; physical-device acceptance pending |
| `com.tridium.modbusCore.messages.ModbusReadRequest` | protocol.rs / message codecs | Rust FC01–04/23 request and response codecs transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusReceivedMessage` | protocol.rs / message codecs | Rust decoded response/exception model transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusResponse` | protocol.rs / message codecs | Rust response decoder and exception model transferred; acceptance pending |
| `com.tridium.modbusCore.messages.ModbusWriteFileRequest` | protocol.rs / FileRecordWriteRequest | Java constructor and writeRtu/writeAscii/writeTcp/getResponseMsgSize/toResponse bytecode ported: inclusive inputData slice semantics represented as an exact byte payload, reference-type-6 record header, record length/data validation, RTU/ASCII/TCP encoders and strict echo verification; regression tests added; TCP client MBAP session and Station runtime queue FC21 through the shared transaction allocator, validate MBAP protocol/length/transaction policy and require the complete echoed request before retiring the allocator ID; serial Station runtime queues FC21 on the single RTU/ASCII bus lane and requires the complete echoed payload; physical-device acceptance pending |
| `com.tridium.modbusCore.messages.ModbusWriteRequest` | protocol.rs / message codecs | Rust FC05/06/15/16 encoders and echo decoders transferred; acceptance pending |
| `com.tridium.modbusCore.point.BEnumBitsPoint` | core.rs / shared runtime service | Rust enum-bits data conversion transferred; Station tree integration pending |
| `com.tridium.modbusCore.point.BEnumBitsWritable` | core.rs / shared runtime service | Rust enum-bits write conversion transferred; Station command integration pending |
| `com.tridium.modbusCore.point.BIModbusBooleanProxyExt` | core.rs / shared runtime service | Rust boolean proxy value/quality bridge transferred; acceptance pending |
| `com.tridium.modbusCore.point.BIModbusEnumBitsProxyExt` | core.rs / shared runtime service | Rust enum-bits proxy value conversion transferred; acceptance pending |
| `com.tridium.modbusCore.point.BIModbusNumericBitsProxyExt` | core.rs / shared runtime service | Rust numeric-bits proxy value conversion transferred; acceptance pending |
| `com.tridium.modbusCore.point.BIModbusNumericProxyExt` | core.rs / shared runtime service | Rust numeric proxy value conversion transferred; acceptance pending |
| `com.tridium.modbusCore.point.BIModbusReadProxyExt` | core.rs / shared runtime service | Rust read proxy lifecycle/quality transferred; acceptance pending |
| `com.tridium.modbusCore.point.BIModbusRegisterBitProxyExt` | core.rs / shared runtime service | Rust register-bit proxy value conversion transferred; acceptance pending |
| `com.tridium.modbusCore.point.BIModbusStringProxyExt` | core.rs / shared runtime service | Rust string proxy encode/decode transferred; acceptance pending |
| `com.tridium.modbusCore.point.BModbusProxyExt` | core.rs / shared runtime service | Rust proxy lifecycle/subscription model transferred; acceptance pending |
| `com.tridium.modbusCore.point.BModbusProxyExt$1` | config.rs / MODBUS_NO_ADDRESS_CHECK_CONTEXT | Rust BasicContext marker transferred; context-aware call-site integration pending |
| `com.tridium.modbusCore.point.BNumericBitsPoint` | core.rs / shared runtime service | Rust numeric-bits point conversion transferred; acceptance pending |
| `com.tridium.modbusCore.point.BNumericBitsWritable` | core.rs / shared runtime service | Rust numeric-bits write conversion transferred; acceptance pending |
| `com.tridium.modbusCore.point.BRegisterBitPoint` | core.rs / shared runtime service | Rust register-bit read conversion transferred; acceptance pending |
| `com.tridium.modbusCore.point.BRegisterBitWritable` | core.rs / shared runtime service | Rust register-bit write conversion transferred; acceptance pending |
| `com.tridium.modbusCore.server.BModbusServerDevice` | server.rs / server runtime | Rust server memory/range/persistence/Unit ID runtime transferred; host I/O pending |
| `com.tridium.modbusCore.server.BModbusServerNetwork` | server.rs / server runtime | Rust server network lifecycle/address registry transferred; host listener integration pending |
| `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry` | server.rs / register ranges and persistence | Rust range validation/persistence transferred; acceptance pending |
| `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable` | server.rs / register ranges and persistence | Rust range table/default/offset validation transferred; acceptance pending |
| `com.tridium.modbusCore.server.datatypes.BModbusServerStringRecord` | server.rs / server_dispatch.rs | FC20 first-match lookup by file number and complete record range; ServerPersistedImage now snapshots/restores each Station-owned BModbusServerStringRecord BBlob separately from the four register-map persistedData arrays; FC21 stages all subrequests on cloned ServerDeviceMemory, validates each against file/start/recordLength, runs Station admission + audit, then commits the entire image atomically; ServerStringRecordState теперь переносит фиксированную длину и повторяемый padding pattern, input/output, writeOnInputChange action payload, асинхронный completion/writeSuccessful event, revision и remote byte image; ServerStringRecordState теперь зарегистрирован в ServerDeviceMemory рядом с File Record blob: FC20 читает общий byte image, FC21 после Station admission синхронно обновляет компонентный output/revision; StationDeviceMemory получил set_string_record_input и complete_string_record_write: writeOnInputChange выдаёт action payload, а успешное завершение обновляет компонент и FC20 byte image атомарно на уровне памяти; ServerUnitDevice exposes both input/action and successful-write completion APIs plus persisted_snapshot; durable host commit and physical transport ACK path still require integration/acceptance |
| `com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest` | server.rs / server runtime | Rust FC20 parser/response builder transferred; acceptance pending |
| `com.tridium.modbusCore.server.messages.ModbusServerReadFileResponse` | server.rs / server runtime | Rust FC20 response builder transferred; acceptance pending |
| `com.tridium.modbusCore.server.messages.ModbusServerReadRequest` | server.rs / server runtime | Rust FC01–04 server read dispatch transferred; acceptance pending |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest` | server.rs / server runtime | Rust FC21 Station-gated write dispatch transferred; acceptance pending |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteFileResponse` | server.rs / server runtime | Rust FC21 echo response builder transferred; acceptance pending |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteReadRequest` | protocol.rs / server_dispatch.rs / station_bridge.rs | Niagara FC23 WriteReadRequest wire layout and response decoder already ported; server dispatch now validates independent read/write ranges, resolves every write register to Station-owned writable Numeric ProxyExt bindings, and calls the new atomic `StationCommandAdmission::admit_write_read_batch` contract to commit the write and return same-transaction readback. The default adapter rejects FC23 fail-closed until atomic Station execution/readback is implemented; no stale server-memory snapshot is substituted. Tests cover success/readback, Station rejection and malformed byte count; Host/Station adapter integration and device acceptance pending |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteRequest` | server.rs / server runtime | Rust FC05/06/15/16 Station-gated write dispatch transferred; acceptance pending |
| Modbus FC22 Mask Write Register | `server_dispatch.rs` + `station_bridge.rs` | FC22 request validation and echoed mask response transferred; resolves exactly one enabled one-register Holding Register Station binding and delegates atomic read/modify/write to `StationCommandAdmission::admit_mask_write`. Default adapter rejects fail-closed; local server-memory snapshots are not used as command authority. Tests cover Station-side mask result, stale local image isolation, malformed request, unmapped address, Station rejection and fail-closed behavior for legacy adapters; Host adapter integration and device acceptance pending | `com.tridium.modbusCore.server.point.BModbusServerBooleanProxyExt` | server_points.rs / Station Point Runtime | Rust boolean server point binding/publication transferred; acceptance pending |
| `com.tridium.modbusCore.server.point.BModbusServerNumericProxyExt` | server_points.rs / Station Point Runtime | Rust typed numeric server point and byte-order publication transferred; acceptance pending |
| `com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt` | server_points.rs / Station Point Runtime | Rust tree parent rules and writable address collision validation transferred; Niagara invalid-address UI behavior pending |
| `com.tridium.modbusCore.server.point.BModbusServerPointFolder` | server_points.rs / Station Point Runtime | Rust tree parent rules and writable address collision validation transferred; acceptance pending |
| `com.tridium.modbusCore.server.point.BModbusServerProxyExt` | server_points.rs / Station Point Runtime | Rust server point binding/config validation and Station-gated write lifecycle transferred; acceptance pending |
| `com.tridium.modbusCore.server.point.BModbusServerRegisterBitProxyExt` | server_points.rs / Station Point Runtime | Rust register-bit server binding/publication transferred; acceptance pending |
| `com.tridium.modbusCore.server.util.TLinkedListElement` | server_queue.rs / owned queue values | Rust ownership replaces intrusive link/manager pointer; acceptance pending |
| `com.tridium.modbusCore.server.util.TLinkedListManager` | server_queue.rs / NiagaraLinkedQueue | Head/tail insert, synchronized size/empty, signal and blocking/timed head removal transferred; acceptance pending |
| `com.tridium.modbusCore.server.util.TLinkedListManager$Enumerator` | server_queue.rs / snapshot | Rust queue snapshot enumeration transferred; acceptance pending |
| `com.tridium.modbusCore.client.ui.BModbusClientPointManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.server.ui.BModbusServerPointManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BFlexAddressFE` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusDeviceManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusController` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusModel` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager` | point_manager.rs / PointManagerModel + PointLearnPlan + HTML5 Point Manager surface | Ported Niagara's exact client 23-column and server 20-column ordered schemas into Rust `PointManagerKind::model()`; distinct manager columns are regression-tested. Add Point dialog defaults (count=1, Modbus address format, Integer type) are represented by `AddPointDefaults`. Rust Station-side Learn/Import transaction supports atomic Replace Existing and Append; typed request validation and proxy ownership are enforced before commit. HTML5 rendering/controller and live Station endpoint binding remain open. Station discovery job lifecycle is Rust-owned: validated Unit-ID scan range, ordered one-at-a-time Host probe dispatch with an in-flight lease, explicit positive/no-response acknowledgement, retry-safe duplicate evidence handling, conflict rejection, attempted/responsive counters, incomplete-scan guard and stable paged results; Discover results now convert into manager-validated DeviceCreatePlans and can be committed through the canonical Station Device Manager batch transaction; A configurable `DiscoveryProbeStrategy` validates FC01–FC04, address/quantity limits and explicit probe identity, builds the exact `ReadRequest` without guessing device registers, and records matching decoded bit/register responses plus valid matching Modbus exception responses as positive device evidence. TCP Station queues probes through MBAP transaction correlation, retains the selected strategy with each transaction, and applies decoded replies/timeouts directly to the DiscoveryJob. Async Serial does the same through its single-flight RTU/ASCII lane. Enqueue failures release the Unit-ID lease for retry; TCP disconnect, serial reconfigure and stop retire pending probes; rejected job completions are retained for retry rather than dropped. TCP and serial Host lifecycle now own the repeated queue-next → bounded socket/port pump → apply response/timeout → next Unit ID loop and transition DiscoveryJob to Completed only after the final Unit ID is acknowledged. TCP Host integration test drives an actual local MBAP exchange through service_discovery; serial Host integration test drives an RTU request/response through a loopback port and the same lifecycle service. HTML5 Point Manager/Discover view and user actions remain pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusAbsAddress` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBeginningBit` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBitNumber` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataSource` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataType` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumRegisters` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumberOfBits` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointController` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointModel` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusRegType` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusStatusType` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusType` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusSlave.BModbusSlaveDevice` | server_units.rs + serial_server_runtime.rs / Serial Slave profile | Rust Unit ID/device memory and Station bridge remain owned by the server registry; shared COM Host pump now drives the physical stream; real-device acceptance pending |
| `com.tridium.modbusSlave.BModbusSlaveDeviceFolder` | serial_slave.rs / Serial Slave profile | Rust tree.rs parent validation transferred; COM host adapter pending |
| `com.tridium.modbusSlave.BModbusSlaveNetwork` | profiles.rs + serial_server_runtime.rs + serial_host_adapter.rs / Serial Slave profile | Rust serial server lifecycle/inter-message delay and shared COM Host pump transferred; platform COM opening/configuration and real-device acceptance pending |
| `com.tridium.modbusSlave.comm.ModbusSlaveRxDriver` | serial_server_stream.rs + serial_host_adapter.rs / Serial Slave RX | Bounded UART reads feed the single RTU/ASCII stream framer; RTU silence and ASCII LF framing remain distinct; real-device acceptance pending |
| `com.tridium.modbusSlave.comm.ModbusSlaveSerialComm` | serial_server_runtime.rs + serial_server_stream.rs + serial_host_adapter.rs / SerialServerStationRuntime + SerialHostAdapter | The same Host pump owns the physical COM/tty handle, feeds bounded RX chunks into the shared RTU/ASCII framer, routes Unit IDs through Station write admission, queues responses until the Station quiet-window gate permits TX, and preserves partial UART writes; Niagara changed() network-property handling now updates child proxy byte order without replacing register images and resets only the partial receive frame when data mode/inter-message timing changes; platform COM opening/configuration and real-device acceptance pending |
| `com.tridium.modbusSlave.comm.ModbusUnsolicitedReceive` | serial_server_runtime.rs + serial_host_adapter.rs / Serial Slave dispatch | Host pump feeds completed frames into Station Unit-ID routing and the fail-closed Station write-admission path; real-device acceptance pending |
| `com.tridium.modbusSlave.comm.UnsolicitedMessageElement` | serial_server_stream.rs + serial_host_adapter.rs / Serial Slave queue | Rust receive ordering and bounded transmit response queue are connected to the shared UART pump; real-device acceptance pending |
| `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager$ModbusSlaveModel` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusTcp.BModbusTcpDevice` | tcp_client_sessions.rs + tcp_client_host_adapter.rs + tcp_client_host_lifecycle.rs / TCP Client Station runtime | Rust Host lifecycle now integrates bounded nonblocking socket read, Station MBAP correlation/point fan-out, request-timeout retirement and bounded partial-write flush in one generation/config-revision-fenced pump; reconnect/backoff remains Host-owned; controller/device acceptance pending |
| `com.tridium.modbusTcp.BModbusTcpDeviceFolder` | tcp.rs / TCP client or gateway profile | Rust tree.rs TCP network/gateway folder parent rules transferred; acceptance pending |
| `com.tridium.modbusTcp.BModbusTcpGateway` | tcp_gateway.rs / TcpGatewayStationRuntime + tcp_gateway_host_lifecycle.rs | One shared TCP socket coordinates child Unit ID runtimes, independent PollGroups, MBAP transaction routing, per-child Station point fan-out, communication health, timeout retirement, write ACK/timeout handoff and lifecycle cleanup; Host now performs a complete bounded read → Station child dispatch → poll-timeout retirement → partial-write flush cycle with generation fencing and reconnect backoff; physical controller acceptance pending |
| `com.tridium.modbusTcp.BModbusTcpGatewayDevice` | tcp_gateway.rs / child Station runtime | Each Unit ID owns its own poll spans, proxy bridge, values, quality and health while sharing only the parent TCP socket and MBAP transaction allocator; acceptance pending |
| `com.tridium.modbusTcp.BModbusTcpGatewayDeviceFolder` | tcp.rs / TCP client or gateway profile | Rust tree.rs gateway child-folder parent rules transferred; acceptance pending |
| `com.tridium.modbusTcp.BModbusTcpNetwork` | tcp.rs / TCP client or gateway profile | Rust TCP client network config/socket timeout/byte order transferred; acceptance pending |
| `com.tridium.modbusTcp.BSocketStatusEnum` | tcp.rs / TCP client or gateway profile | Rust TCP socket status enum transferred; acceptance pending |
| `com.tridium.modbusTcp.comm.ModbusTcpComm` | tcp.rs / TCP client or gateway profile | Rust TCP session and MBAP stream framing transferred; socket host adapter pending |
| `com.tridium.modbusTcp.comm.ModbusTcpRxDriver` | tcp.rs / TCP client or gateway profile | Rust TCP response decoder/timeout transaction handling transferred; acceptance pending |
| `com.tridium.modbusTcp.comm.ModbusTcpSendRequest` | tcp.rs / TCP client or gateway profile | Rust pending request/response lifecycle transferred; acceptance pending |
| `com.tridium.modbusTcp.comm.ModbusTcpTxDriver` | tcp.rs / TCP client or gateway profile | Rust TCP request encoders/transaction ID allocator transferred; acceptance pending |
| `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager$ModbusTcpModel` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager$ModbusTcpGatewayModel` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice` | tcp_server.rs / TCP Slave Station profile | Rust server Unit ID device/memory model transferred; acceptance pending |
| `com.tridium.modbusTcpSlave.BModbusTcpSlaveDeviceFolder` | tcp_server.rs / TCP Slave Station profile | Rust tree.rs TCP slave folder parent rules transferred; acceptance pending |
| `com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork` | tcp_server_sessions.rs + tcp_server_host_adapter.rs / TCP Slave Station + Host | Station aggregate owns Niagara network/session/Unit ID/idle-expiry semantics; Rust Host adapter now owns nonblocking OS listener and peer sockets, enforces connection cap, reads bounded chunks and preserves partial writes in bounded queues; Host still orchestrates socket events into Station sessions |
| `com.tridium.modbusTcpSlave.comm.ModbusTcpServer` | tcp_server_host_adapter.rs + tcp_server_sessions.rs / TCP Slave Host adapter | Rust nonblocking listener bind/accept, bounded per-peer reads, partial-write queue, peer snapshots and deterministic close/shutdown transferred; Station MBAP/session dispatch remains in tcp_server_sessions.rs |
| `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession` | tcp_server.rs / TCP Slave Station profile | Rust per-socket TCP session manager is now driven by TcpServerHostAdapter::pump_station: real accept/read/MBAP Unit-ID dispatch/Station admission/response queue/partial socket flush and idle-expiry reconciliation share one bounded Host pump; controller acceptance pending |
| `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession$ReceiveDriver` | tcp_server.rs / TCP Slave Station profile | Rust per-session incremental MBAP decoder transferred; acceptance pending |
| `com.tridium.modbusTcpSlave.comm.ModbusUnsolicitedReceive` | tcp_server.rs / TCP Slave Station profile | Rust TCP server dispatcher/Unit ID routing is wired through the live Host pump into Station-owned server devices and admission; controller acceptance pending |
| `com.tridium.modbusTcpSlave.comm.UnsolicitedMessageElement` | tcp_server.rs / TCP Slave Station profile | Rust TCP server decoded-request dispatch queue/order transferred; acceptance pending |
| `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager$ModbusTcpSlaveModel` | HTML5 Device/Point/Network Manager | Workbench UI only; Rust runtime intentionally excludes it, HTML5 manager port pending |
| `com.tridium.modbusTcpSlaveMigrator.BModbusTcpSlaveConverter` | modbusTcpSlaveMigrator-wb.jar | Workbench-only migration helper; intentionally excluded from Rust runtime transfer, HTML5 import migration remains separate |

## Правило приёмки

Для каждого класса:
1. Зафиксировать все public/protected methods и свойства.
2. Извлечь default values, enum ordinals, facets/ranges и lifecycle callbacks.
3. Разобрать ветвления bytecode и ошибки, включая unusual/legacy behavior.
4. Назначить Rust domain/service/transport/UI target; Baja base class заменять Station contract, а не JVM shim.
5. Добавить тесты по happy path, границам, ошибкам, restart/persistence и concurrency.
6. Снять отметку complete только после diff review и green CI.

Пока в этом PR завершены только перечисленные в NIAGARA_MODBUS_PORT_PLAN_RU.md первые domain/wire slices. Остальные классы остаются открытыми.


## Перенос крупного серверного/Station слоя (2026-12-27)

Добавлены в Rust crate `avic-modbus`:

- `station_bridge.rs` — единый мост client proxy → canonical Station point image (value/quality/revision), Station point → Modbus server memory и входящая server write → Station command admission. Целевой физический выход не выбирается по входящему Modbus адресу: адрес разрешается через Station-owned `ServerPointBinding`, после чего передаётся только `station_point_id` в `StationCommandAdmission`.
- `server_dispatch.rs` — единый разбор server request PDU для FC01/02/03/04, FC05/06, FC15/16 и FC20/21; ошибки переводятся в Modbus exception response. FC20/21 используют серверный File Record store.
- `lib.rs` — публичный экспорт Station bridge и server dispatcher.

**Статус переноса:** это существенный функциональный перенос, но не закрытие всего Niagara Modbus. Новый мост пока требует подключения к реальному Station command gate и transport accept loops. Не объявлять end-to-end готовность до стендового прохождения TCP + RTU/ASCII, client polling, Station write admission и server File Record.

**Проверки отложены по указанию:** сборка, тесты, fmt и clippy не запускались до завершения крупного переноса. После переноса обязательны полная проверка crate и end-to-end acceptance.


### Дополнение: server dispatcher FC23 (2026-12-27)

- `server_dispatch.rs`: добавлен FC23 (Write Multiple Registers / Read Holding Registers). Парсер проверяет длину PDU, ненулевые read/write quantities и соответствие byte-count количеству записываемых регистров. Запись проходит через `StationModbusBridge::admit_server_write(FC16,...)`, чтение выполняется из holding-register image, ответ возвращает только считанные регистры с byte-count.
- Уточнение: FC20/FC21 обработаны на уровне server dispatcher и `ServerDeviceMemory`; FC21 теперь действительно обновляет File Record store после успешной Station admission и возвращает echo request data. Bytecode `BModbusServerDevice.getFileRecordData/setFileRecordData` и `BModbusServerStringRecord.containsRecords/getBytes/setBytes` сверены: читается/пишется только целый диапазон одной записи; поиск идёт по вложенным server components в порядке обхода.
- Проверки по-прежнему отложены до окончания крупного Java→Rust переноса, как потребовано. Новые участки пока не объявляются проверенными.


## Перенос TCP server framing (2026-12-27)

Добавлен `avic-modbus::tcp_server_runtime`:
- инкрементальный MBAP decoder на каждое TCP-соединение;
- корректная обработка частично пришедших заголовков/тел и нескольких ADU в одном TCP read;
- проверка Protocol ID и диапазона MBAP Length до выделения PDU;
- ограничение входного буфера и сброс повреждённого потока;
- восстановление ответа с исходными Transaction ID и Unit ID через общий `ServerDispatchResult`.

Добавлен `dispatch_tcp_server_chunk`: полные ADU из конкретной TCP-сессии передаются в единый `dispatch_server_request`, а записи проходят через `StationCommandAdmission`; ответы кодируются с исходными Transaction ID и Unit ID. Это связывает framing с диспетчером, но не заменяет системный listener/socket loop: accept/read/write/reconnect и привязка сессии к `TcpServerConnections` ещё требуют интеграции с Station host. Сборки и тесты отложены до окончания крупного переноса по запросу.


## Перенос Serial Server RTU/ASCII (2026-12-27)

Добавлен `serial_server_runtime`:
- принимает одну полную RTU или ASCII рамку;
- проверяет CRC16 RTU или ASCII LRC до обработки;
- передаёт payload в единый `dispatch_server_request`, не создавая отдельную серверную логику;
- все записи проходят через тот же Station command admission;
- формирует RTU CRC или ASCII LRC/hex ответ, сохраняя Unit ID;
- TCP mode отклоняется этим адаптером, поскольку для него отдельный MBAP decoder.

Это framing/dispatch adapter, не физический serial-port driver: открытие COM, управление baud/parity/stop bits, очередь передачи, тайминги half-duplex и восстановление порта остаются интеграцией Station host. Сборка и тесты пока не запускались.


## Перенос асинхронного Serial Server stream (2026-12-27)

Добавлен `serial_server_stream`:
- RTU кадрирование по межсимвольной тишине, без предположения о границах UART read;
- ASCII кадрирование от ':' до LF с перезапуском неполного кадра при новом ':';
- ограничение размера входного кадра, защита от немонотонных временных меток;
- очередь завершённых RTU кадров, чтобы следующий байт после межкадровой паузы не терял предыдущий запрос;
- межсообщенческая задержка и rx-priority как политика допуска передачи;
- `dispatch_next_serial_frame` передаёт очередь в единый Station-gated `dispatch_serial_server_frame`.

Ограничение: модуль задаёт поведение stream/scheduler, но не открывает COM-порт и не выполняет физическую запись UART. Эти операции принадлежат Station host serial adapter. Проверки отложены до завершения переноса.


## Перенос TCP socket session и client MBAP lifecycle (2026-12-27)

Добавлен `tcp_server_sessions`:
- отдельный incremental MBAP decoder на каждое принятое соединение;
- лимит одновременных соединений;
- peer/session registry, закрытие и очистка частичных кадров;
- idle timeout с выдачей ID соединений для закрытия OS socket на стороне Station host;
- обработка каждого read chunk через общий Station-gated dispatcher и возврат ordered response ADU.

Расширен `TcpClientRuntime`:
- выделение transaction ID и формирование MBAP ADU для ReadRequest;
- выделение transaction ID и формирование MBAP ADU для WriteRequest;
- корреляция ответа с outstanding transaction ID.

Ограничение: это транспортная session-модель и формирование/корреляция ADU. Фактический bind/listen/accept/read/write/connect/reconnect сокетов остаётся обязанностью Station host adapter; в `avic-modbus` нет сетевых runtime dependencies. Проверки намеренно отложены до окончания переноса.


## Уточнение Station bridge и Modbus exception mapping (2026-12-27)

- `station_bridge.rs`: добавлена отдельная ошибка `UnknownServerDevice` вместо маскировки отсутствующего server device как `IllegalDataAddress` памяти.
- `BridgeError::modbus_exception_code`: ошибки разбиты по классам Modbus — unsupported function (1), illegal data address (2), illegal data value (3), server device failure (4).
- `server_dispatch.rs`: исключение Station admission теперь сохраняет этот код, а не сводит все ошибки Station к коду 2. Отказ LEASE/ARB/VALID или ошибка выполнения не подтверждается как ошибка адреса.
- Проверки сборки/тестов намеренно отложены до завершения крупного переноса, согласно требованию вести их после переноса.


## Дополнительный перенос по bytecode Niagara ZIP — 2026-12-27

Новые участки перенесены в той же Modbus-ветке. Поведение сверялось с `modbusCore-rt.jar`, `modbusTcp-rt.jar`, `modbusSlave-rt.jar`, `modbusTcpSlave-rt.jar` и `modbusAsync-rt.jar` из `niagara.zip`.

| Niagara Java behavior | Rust target | Подтверждённые commits | Состояние |
|---|---|---|---|
| `BModbusServerBooleanProxyExt` | `server_points.rs`, `station_bridge.rs` | `e9c2f912`, `323e797a` | Boolean привязан к одному coil/discrete input; у Boolean нет RegisterBit offset. |
| `BModbusServerRegisterBitProxyExt` | `server_points.rs`, `station_bridge.rs` | `94a03a80` | Bit 0..15 извлекается из 16-bit register без proxy byte-order преобразования; при публикации изменяется только заданный бит, остальные сохраняются. Поддержаны Holding/Input Register. |
| `BModbusRegisterRangeEntry`, `BModbusServerDevice.init*Map` | `server.rs` | `00e8ccc7` | Реализованы restore/snapshot persistedData для coil и register ranges. Discrete Input остаётся нулевым после старта. `criticalData` — persistence flag, не формат данных. |
| `BModbusTcpSlaveNetwork.findModbusDevice`, `ModbusUnsolicitedReceive` | `server_units.rs`, `server_dispatch.rs`, TCP/serial runtime | `4ed16b71`, `1617028d`, `fb6d250f`, `a2195216`, `1d50cfb2`, `2ea9d084`, `440bc18d` | TCP и serial выбирают отдельную память/Station bindings по Unit ID. Неизвестный или disabled Unit ID не получает ответа. Реестр связан с duplicate-address set: `84153b30`, `24be42e5`. |
| `ModbusTcpServer`, `ModbusTcpSlaveSession` | `tcp_server_runtime.rs`, `tcp_server_sessions.rs` | `1fdc7d54`, `9756adcd`, `0d26229b`, `a5cec6d9`, `e8c614ce` | Listener lifecycle, порт, socket timeout, max/current connections, per-socket MBAP decoder, idle expiry и shutdown accounting. |
| `ModbusMessage.getResponseMsgSize`, `ModbusAsyncTxDriver`, `ModbusAsyncRxDriver` | `protocol.rs`, `serial_rx.rs`, `transport_runtime.rs` | `9f3a6fef`, `2889e136`, `9d2a9a0c`, `6ac24ed3`, `35e18218`, `d8aeb950` | Перенесены точные RTU response sizes, frameStart, exception-size override, minRxFrameEnd, max inter-character timeout, quiet window и RX thread priority 7/5. |
| `ModbusSlaveSerialComm.performInterMessageDelay` | `transport_runtime.rs`, `serial_server_stream.rs` | `caa0776d`, `cd02712d`, `41780d0e`, `54cdd2f8` | Межсообщенческая задержка считается от последнего принятого сообщения. RX priority не подменяет протокольный таймер и не управляет допуском TX. |
| TCP client transaction/response path | `transport_runtime.rs`, `tcp_client_sessions.rs`, `protocol.rs` | `1ae37d55`, `87dfd24a` | Сформированы read/write request lifecycle и response correlation; дополнительно добавлены per-session decoder, partial/coalesced ADU handling и write echo validation в текущей ветке. |

**Граница текущего переноса:** проверку сборки и тесты ещё не запускал — они остаются после крупного переноса. Физический TCP bind/accept/read/write и COM handle открывает Rust Station host adapter; Modbus crate владеет протокольной обработкой, Unit ID routing, сессиями и Station-gated dispatch.


### Дополнение: TCP Gateway, Preset и Exception Status

| Niagara Java classes | Rust target | Перенесённая семантика |
|---|---|---|
| `BModbusTcpGateway`, `BModbusTcpGatewayDevice` | `tcp_gateway.rs`, `tcp_client_sessions.rs` | Один общий TCP endpoint обслуживает несколько child Unit ID; ответы маршрутизируются обратно к правильному child device. Учтены endpoint-change reconnect, socket status, max-fails-until-device-down, ping success/failure и per-child request/timeout counters. |
| `BModbusClientPresetCoils`, `BModbusClientPresetRegisters`, `BModbusClientNetwork` | `preset.rs`, `profiles.rs` | `useForceMultipleCoil` и `usePresetMultipleRegister` выбирают FC05/FC06 либо FC15/FC16; длинные массивы разбиваются на Modbus-лимиты, проверяется полный адресный диапазон. |
| `ModbusReadExceptionStatusRequest/Response`, `BModbusClientExceptionStatus` | `exception_status.rs`, `comm_status.rs` | FC07 RTU/ASCII/TCP, 1 или 2 байта статуса, response-size, bits 0..15, last-success/last-failed timestamps, fault cause и Niagara initial OK_NOT_ACTIVE status. |
| `BCommStatus`, `BCommStatusEnum` | `comm_status.rs` | Перенесены enum ordinals и отдельное соответствие errorCode для Modbus exception, CRC/LRC, timeout, down/fault/disabled. |
| `ModbusTcpRxDriver` | `tcp_client_sessions.rs`, `transport_runtime.rs` | Pending transaction получает время отправки; timeout снимает только конкретную транзакцию, не закрывая исправный TCP socket. |

Дополнительная сверка серверной таблицы функций показала, что Niagara `ModbusUnsolicitedReceive` обслуживает FC01–06, FC15–16 и FC20–21; FC23 сервером не обрабатывается. Rust server dispatcher приведён к этому поведению: FC23 возвращает Illegal Function, хотя клиентский FC23 codec остаётся отдельной возможностью протокольного слоя (`040f6bde`).


### Дополнение: network byte order и typed server point values

- `BModbusNetwork` long/float byte-order свойства перенесены в `ModbusDataOrderConfig`; Java default для обоих — `order3210`. Профили TCP client, TCP gateway, TCP slave, serial slave и async serial теперь несут эти настройки (`c6b0c3fb`, экспорт `5426bf31`, resolver `dc81c44c`).
- `BModbusServerNumericProxyExt`: typed Station values кодируются через Niagara data type и правильный network long/float order. `ServerUnitDevice.from_config_with_network` применяет эти параметры к server bindings (`eb5b3c93`, `896a2901`, `ba9a17ec`).
- Добавлен единый путь Station publication в ту же `ServerDeviceMemory`, которую использует входящий Unit ID dispatcher; typed и raw публикации не расходятся по двум копиям памяти (`f016e795`, `99a3c9e1`, `ed66f2bd`).
- Устранён дублирующийся `AsyncSerialNetworkConfig`: теперь единый Niagara profile формирует `SerialRxConfig`, вместо двух параллельных структур (`fa7d24b1`, `5d2d072c`).


### Дополнение: полный async serial client transaction

- `ModbusAsyncSerialComm` / `ModbusAsyncTxDriver` теперь имеют session manager `AsyncSerialClientSession`: очередь одного outstanding request, RTU/ASCII TX, expected response length, ожидание `minRxFrameEnd` и `interMessageDelay`, RX byte pump, частичный frame timeout и transaction timeout без закрытия serial bus (`05bb4e44`, `a2e9d4aa`, `1b39f86e`).
- Добавлены единые RTU/ASCII/TCP write-echo decoders: проверяются Unit ID, function, address и echoed value/quantity; исключительные ответы считаются завершённой транзакцией, а не разрывом транспорта (`23fe8658`, экспорт `98a008b1`).


### Дополнение: Niagara tree semantics и server writable-point collisions

- `BModbusAsyncDeviceFolder`, `BModbusSlaveDeviceFolder`, TCP client/gateway/slave folders, client/server PointDeviceExt и PointFolder получили Rust tree model с проверкой допустимого родителя (`tree.rs`). Это модель Station tree, не HTML5 manager UI.
- `BModbusServerPointDeviceExt.childParented` / `BModbusServerPointFolder.childParented`: перенесена проверка коллизий writable server points. Совпадающие Coil/Holding spans и одинаковый RegisterBit теперь fail-closed при построении Station bridge; разные RegisterBit в одном слове остаются допустимыми.
- `BModbusServerPointDeviceExt` typed read/write теперь идёт через тот же Unit ID-owned memory: Station readback, numeric encode/decode и network byte order используют общий binding; входящие writes проходят Station admission.
- UI manager классы Workbench намеренно остаются отдельной задачей HTML5 Device/Point/Network Manager; они не переносятся в Rust runtime.


### Дополнение: per-device override (BModbusClientDevice)

Java `isPresetMultiple()` и `isForceMultiple()` сначала проверяют `BModbusConfig.overrideNetwork`: при включённом override берут write flags из `BModbusClientConfig`, иначе — из `BModbusClientNetwork`. Тот же override применяется к long/float byte order. Это перенесено в `ModbusClientConfig.effective_write_flags/effective_data_order` и `PresetWriteMode.resolve`; добавлены preset builders с учётом device + network config.


### Дополнение: BModbusClientDevice status monitor ping

Bytecode BModbusClientDevice.doPing/getPingRequest сверено непосредственно с modbusCore-rt.jar:
- pingAddressRegType selects FC03 for Holding and FC04 for Input.
- Long and Float monitor values read two registers; Integer, SignedInteger and UnsignedLong read one.
- The configured device address is the request Unit ID; the configured FlexAddress is converted to the zero-based wire address and rejected if it cannot fit u16.
- A non-null response is considered reachable except Modbus gateway exceptions 10 and 11. No response and these two gateway exceptions increment pingsFailed; Niagara declares the device down only when the count is strictly greater than maxFailsUntilDeviceDown, then resets the count on a reachable response.

Rust targets: config.rs::build_ping_request, runtime.rs::PingHealth. Regression cases were added but intentionally not run before completion of the bulk port.


### Дополнение: Host serial handle lifecycle и восстановление

- Добавлен `serial_host_lifecycle.rs`: единый Rust Host supervisor владеет жизненным циклом уже сконфигурированного физического COM/tty handle через `SerialHostAdapter`.
- Открытие выполняется Host-supplied opener; после I/O failure handle немедленно закрывается, восстановление идёт с bounded exponential backoff.
- Повторное открытие защищено одновременно Station Generation и revision конфигурации порта: устаревший runtime не может поднять старый порт после redeploy/reconfigure.
- `stop` освобождает handle и отменяет запланированный retry. Состояния Stopped/Open/Backoff/Faulted доступны Station Host.
- Граница остаётся явной: OS-specific COM/tty open, baud/parity/data bits/stop bits и RS-485 DE/RTS должны быть реализованы Host opener из проверенной Host-конфигурации. Этот модуль не подменяет эти платформенные операции и не объявляет физический порт открытым без успешного opener.
- Добавлены unit tests для open/stop, I/O failure, backoff, retry deadline и Generation fencing. CI запускается после этого переноса.

## TCP Client Host socket pump (2026-12-28)

Добавлен `tcp_client_host_adapter.rs` как Host-side транспортная половина Niagara `ModbusTcpComm` / `ModbusTcpRxDriver` / `ModbusTcpTxDriver`:
- оборачивает уже подключённый nonblocking `TcpStream`, открытый Host;
- ограничивает размер одного чтения и суммарную очередь TX;
- сохраняет остаток частичной записи и повторяет её на следующих Host pump;
- передаёт принятые MBAP bytes в `TcpClientStationRuntime::receive`, где остаются decoder, transaction correlation, poll response assembly и Station point fan-out;
- вызывает Station timeout processing, а EOF/I/O failure закрывает логическую сессию и очищает старые queued ADU;
- connect/reconnect, DNS, endpoint retry и OS socket creation остаются Host lifecycle responsibility; модуль не изображает подключение успешным до фактического connected stream.

Добавлены тесты на порядок partial writes, bounded TX queue, bounded RX chunk и EOF detection. Экспортировано из `avic-modbus::lib`. Полный CI запускается после завершения этого переноса.

### Дополнение: TCP Client Host socket и reconnect lifecycle (2026-12-28)

- `tcp_client_host_adapter.rs`: Host-side bounded adapter для уже подключённого nonblocking TCP stream. MBAP ADU TX queue ограничена; partial writes сохраняются; bounded RX передаётся в `TcpClientStationRuntime`; timeout/EOF обрабатываются в том же Station session.
- `tcp_client_host_lifecycle.rs`: Host-supplied DNS/connect opener, владение socket adapter, bounded exponential reconnect backoff, немедленное освобождение старого stream при I/O failure, Generation + endpoint config revision fencing и stop.
- Host обязан передать stream только после успешного реального connect; Rust Modbus не объявляет socket connected по факту запуска retry.
- Тесты добавлены для bounded queue/RX, partial writes, EOF, connect ownership, reconnect, stale Generation/revision и stop. Проверки выполняются после завершения переноса.


## Дополнение: индивидуальный опрос ProxyExt (28.12.2026)

- Niagara BModbusProxyExt.poll() и ветка readUnsubscribed() теперь имеют отдельный Rust planner plan_unsubscribed_proxy_read().
- Если ProxyExt не попал в активный Poll Config span, planner формирует индивидуальный запрос:
  - Holding Register → FC03;
  - Input Register → FC04;
  - Discrete Coil → FC01;
  - Discrete Input → FC02.
- План содержит ReadUnsubscribedProxy / PollPointProxy, transport chunks, готовые ReadRequest PDU и размер буфера для регистров.
- Невалидный адрес и нулевая ширина отклоняются до постановки в транспортную очередь.
- Planner не выполняет socket/serial I/O и не меняет Station Point: исполнение и публикация результата остаются за Station session/bridge.
- Добавлены тесты формирования FC04 и FC02 и отказа для невалидного/нулевого диапазона.
- Ограничение: этот коммит закрывает построение индивидуального запроса; корреляция ответа с ProxyExt и вызов complete_client_point_poll() из TCP/serial session loop остаются следующим интеграционным шагом.


## Дополнение: исполнение индивидуального ProxyExt poll через TCP и Async Serial (28.12.2026)

- Rust Station теперь исполняет индивидуальный BModbusProxyExt.poll()/readUnsubscribed() через существующие транспортные сессии, а не только строит PDU.
- Конфигурация адреса/типа/ширины берётся из канонической Station-привязки ProxyExt (`client_proxy_poll_config`); транспорт не принимает произвольную конфигурацию точки от вызывающего кода. Опрос разрешён только для Running ProxyExt, назначенного на PointPoll, а не на DevicePoll.
- TCP: атомарная постановка набора MBAP read-запросов, correlation transaction ID → ProxyExt, сбор ответов в исходный буфер, публикация через `complete_client_point_poll`; timeout снимает соседние транзакции и выставляет Fault.
- RTU/ASCII: один запрос в полёте на физическую шину, последовательная выдача дополнительных chunks после ответа и quiet-window, сбор исходного буфера и публикация в Station; timeout/перенастройка канала переводит точку в Fault.
- Добавлены TCP tests на реальный MBAP response → Station Point и timeout, Serial tests на single-flight, RTU response → Station Point и timeout.
- Исправлены два тестовых обращения к несуществующему `ClientWireMode::Tcp`: TCP/RTU режим называется `TcpOrRtu`.
- Следующий незакрытый перенос: Niagara BPollFrequency semantics / периодический Poll Scheduler и расписание отдельных device PollGroup; точные временные значения частот не подменять догадками, пока не восстановлены из Niagara API/архива.


## Дополнение: BPollScheduler и BBasicPollGroup rate buckets (28.12.2026)

- Повторно разобран байткод `basicDriver-rt.jar` из `niagara.zip`: `BBasicPollGroup.readSubscribed()` добавляет pollable в подписанный список и при первой подписке регистрирует его в `BPollScheduler`; `readUnsubscribed()` снимает регистрацию после ухода последнего подписанного ProxyExt.
- `BBasicPollGroup.getPollFrequency()` начинает с `slow` и выбирает минимальный `BPollFrequency` среди подписанных ProxyExt, то есть группу обслуживает самая быстрая частота её точек. `BModbusClientDevice.pollFrequency` инициализируется значением `normal`.
- Добавлен `poll_scheduler.rs`: Rust `StationPollScheduler`, buckets Fast/Normal/Slow, LIFO Dibs stack для новых подписок, single-flight выдача, распределение обычных pollables по интервалу, повторное построение расписания через 10 секунд, suspend/resume Poll Enabled, unsubscribe, изменение частоты и индивидуальное включение pollable.
- `PollSchedulerConfig` имеет типовые Niagara defaults 1000/5000/30000 ms и 10000 ms rebuild, но все интервалы конфигурируемые и проверяются на ноль. Названия Fast/Normal/Slow не задают принудительный порядок фактической длительности: допустимы пользовательские интервалы в любом порядке.
- `PollFrequency` в `config.rs` теперь преобразует только Niagara tags `fast`, `normal`, `slow` в rate buckets; неизвестный tag возвращает ошибку, не подменяется `normal`.
- Добавлены тесты для enum tags/default rates, LIFO Dibs, распределения bucket, произвольного порядка интервалов, Poll Enabled, group fastest-frequency и некорректного завершения poll.
- Граница текущего переноса: scheduler API и модель buckets реализованы и экспортированы; автоматическая регистрация Station ProxyExt/Device PollGroup из конфигурации и вызов `next_due()` из TCP/serial host pump ещё требуют интеграции. Сквозной транспортный acceptance не заявляется.


## Дополнение: исполнение BPollScheduler через TCP/Async Serial Host (28.12.2026)

- `TcpClientStationRuntime` и `AsyncSerialClientStationRuntime` теперь содержат Station-owned `StationPollScheduler`; регистрация/отписка ProxyExt связывает pollable ID с Unit ID и Niagara `PollRate`.
- `schedule_due_proxy_poll(now_ms)` выбирает due ProxyExt и ставит его запрос через уже существующий Station queue: MBAP transaction/session для TCP либо единственную RTU/ASCII half-duplex lane для Serial. Unit ID передаётся при регистрации в Station, не выводится из произвольного сетевого ввода.
- TCP Host `pump_station()` вызывает scheduler tick, ставит все сформированные MBAP кадры в существующий bounded socket write queue, принимает ответы через `receive_at()` и освобождает scheduler single-flight после завершения ProxyExt response batch. Тайм-аут закрывает логический poll, но не TCP соединение.
- Serial Host `pump_client()` вызывает scheduler tick и передаёт кадр через существующий serial adapter; выдача приостанавливается пока занята PollGroup, индивидуальная точка или ping. Завершение ответа/тайм-аут закрывает scheduler slot.
- При потере TCP поколения, Stop или изменении serial receiver/порта незавершённый scheduled ProxyExt получает Fault и возвращается в LIFO Dibs через `retry_poll()`, чтобы новая транспортная сессия повторила чтение.
- Добавлены Station tests: TCP scheduler → MBAP queue → decoded response → Station Point → следующий due tick; Serial scheduler → RTU queue → CRC response → Station Point → следующий due tick; отдельный тест восстановления scheduler после transport reset.
- Регистрация расписания пока вызывается из Station lifecycle через `register_scheduled_proxy_poll(proxy_id, unit_id, rate, now_ms)`; автоматическое восстановление подписок из persistent Station tree/config после загрузки станции — следующий незакрытый lifecycle участок.


## Дополнение: восстановление периодических подписок при загрузке Station (28.12.2026)

- TCP и Async Serial Station получили `restore_scheduled_proxy_polls()`: полный список `(ProxyExt ID, Unit ID, PollRate)` восстанавливается атомарно после загрузки модели/перезапуска Station.
- Восстановление сначала валидирует каждую ProxyExt через Station Bridge и собирает новый scheduler + Unit-ID map; только после успешной проверки всего набора заменяет действующее расписание. Дубликат ID, отсутствующий ProxyExt или некорректный rate не оставляет частично восстановленную очередь.
- Добавлены TCP и Serial tests, подтверждающие atomic rollback при дублированном ProxyExt ID; действующая подписка и Dibs stack сохраняются.
- Сериализация и получение списка регистраций из persistent Project/Station Store остаются на стороне существующего Station deployment/engineering lifecycle; новые транспортные Host не читают файлы и не владеют конфигурацией.


## Дополнение: Device Poll Config → BPollScheduler → TCP/Serial PollGroup (28.12.2026)

- Строки Niagara Device Poll Config теперь могут регистрироваться как самостоятельные Station pollables через `register_scheduled_device_poll_group()`: сохраняются span index, `PollGroupItem`, wire mode, Unit ID и частота Fast/Normal/Slow.
- TCP Host scheduler tick выбирает Device PollGroup или индивидуальный ProxyExt в общем Station scheduler и отправляет группу через существующий MBAP transaction queue. Полный response batch собирается по transaction ID, после чего `complete_client_device_poll_responses()` передаёт данные через Station Bridge всем ProxyExt, подписанным на соответствующий span.
- Async Serial использует тот же общий scheduler, но сохраняет единственную физическую half-duplex lane: первая часть PollGroup уходит через serial queue, следующие chunks выдаются только после ответа и RX quiet window; после последнего ответа выполняется Station fan-out и освобождается scheduler slot.
- Тайм-аут/обрыв TCP возвращает scheduled group в Dibs для новой транспортной генерации; serial timeout, Stop и изменение receiver/порта делают то же самое. Пустые/disabled PollGroup не удерживают scheduler single-flight.
- `restore_scheduled_proxy_polls()` сохраняет уже зарегистрированные Device PollGroup при восстановлении индивидуальных ProxyExt подписок; scheduler собирается заново до атомарной замены.
- Добавлены TCP и Serial end-to-end Station tests для scheduled Device PollGroup → wire frame → response decode → ProxyExt → Station Point с Good quality. Реальное выполнение тестов ожидает Rust toolchain/CI.


## Дополнение: автоматическая регистрация строк Poll Config и частота группы (28.12.2026)

- TCP/Async Serial Station получили `register_scheduled_poll_config_table()`: метод материализует весь `PollConfigTable` через `to_poll_group_items()`, сохраняет порядок строк как `span_index` и регистрирует каждую строку в общем Niagara scheduler.
- Для каждой строки частота вычисляется по подписанным ProxyExt: `effective_group_poll_frequency()` выбирает самый быстрый rate; если группа пуста — Slow, как в `BBasicPollGroup.getPollFrequency()`.
- Таблица, массивы стабильных scheduler IDs и наборы rates проверяются до регистрации; если одна из строк не проходит проверку, уже добавленные строки этой операции откатываются. Действующие ProxyExt subscriptions не смешиваются с отдельными Device PollGroup registrations.
- Восстановление ProxyExt-подписок сохраняет зарегистрированные Device PollGroup и их частоты, чтобы Station reload не оставлял строки Poll Config без расписания.
- Тесты TCP и Serial покрывают scheduled Device PollGroup до Station Point, включая response decode, proxy fan-out и Good quality. Локальная проверка Rust невозможна в текущей среде: `cargo` и `rustc` не установлены; GitHub Actions для текущего HEAD проверяются отдельно.


### Дополнение: Station Bridge для ReadAllUnsubscribedProxies fallback (28.12.2026)

- Добавлена детерминированная выборка всех работающих и подписанных ProxyExt, принадлежащих конкретному Device Poll Config span.
- Добавлен отдельный доступ к канонической ProxyExt-конфигурации для detached PollGroup fallback: он допускает DevicePoll ProxyExt только при совпадении last_poll_span, активной подписке, Running state, валидном адресе и ненулевой ширине.
- Обычный client_proxy_poll_config() по-прежнему запрещает индивидуальный опрос точек, назначенных активной Device PollGroup; новый accessor не ослабляет этот контракт.
- Это закрывает Station-side enumeration/validation для Niagara ReadAllUnsubscribedProxies. Исполнение очереди fallback-запросов в TCP/Async Serial и сквозные тесты остаются следующим транспортным шагом; завершённым перенос не объявляется.


## Дополнение: исполнение ReadAllUnsubscribedProxies в TCP Station (28.12.2026)

- Для активной строки Device Poll Config с device_attached=false TCP scheduler больше не пытается отправить обычный групповой запрос с отсутствующим устройством.
- Station Bridge перечисляет подписанные ProxyExt, назначенные точному span_index, и проверяет каждый через отдельный detached-only accessor. Адрес, регистровый тип и ширина берутся только из канонической Station ProxyExt-конфигурации.
- TCP Station формирует индивидуальные FC01–FC04 read batches для всех подходящих ProxyExt и отправляет их через общий MBAP transaction manager. Ответы могут приходить в произвольном порядке; каждый результат проходит обычный ProxyExt decode → Station Point quality/value path.
- Scheduler сохраняет один in-flight Device PollGroup ID на всю fallback-группу и освобождает его только после завершения всех индивидуальных ответов. Timeout одной точки retire-ит только её batch; остальные продолжают обрабатываться. При ошибке подготовки/очереди уже созданные batches отменяются rollback.
- Добавлен TCP Station test: detached Device Poll Config → индивидуальный MBAP read → decoded response → Station Point с Good quality → освобождение group scheduler slot.
- Ограничение: эквивалентное последовательное исполнение на Async Serial ещё не перенесено. Для RS-485 оно должно сохранять единственную half-duplex lane и RX quiet-window между отдельными ProxyExt. HTML5 Modbus Device/Point Manager и реальные TCP/RTU controller acceptance также остаются открытыми.
- Проверка компиляции и тестов не заявляется: в рабочей среде нет cargo/rustc; CI проверяется по новому commit SHA.


## Дополнение: ReadAllUnsubscribedProxies на Async Serial (28.12.2026)

- Реализован detached Device PollGroup fallback на Station-owned Async Serial runtime: активная группа удерживает один scheduler lease, ProxyExt читаются последовательно по одной RTU/ASCII транзакции на физической линии.
- Следующий ProxyExt выпускается только на очередном Host pump tick после RX completion и проверки SerialBusRuntime transmit/quiet-window gate; параллельных запросов на RS-485 не создаётся.
- Каждый ответ проходит штатную сборку chunk response и Station Bridge Point update. Ошибка/timeout отдельного ProxyExt не подменяет адреса и не мешает обработке следующих участников группы.
- При unregister detached-группы уже переданный в линию запрос дренируется для сохранения framing, но его поздний ответ fenced и не обновляет Station Point. При смене framing/физического порта fallback scheduler lease возвращается в retry.
- Добавлен тест двух ProxyExt: первый RTU response обновляет первый Station Point, второй запрос не ставится параллельно, второй response обновляет второй Point, после чего общий scheduler lease освобождается.
- Тесты и сборка ещё не запускались: локально отсутствуют cargo/rustc; CI для нового HEAD должен быть проверен отдельно. Физический RS-485 acceptance остаётся открытым.


## Дополнение: unregister detached TCP PollGroup и retirement незавершённых ProxyExt (28.12.2026)

- Niagara lifecycle semantics: удаление/изменение detached Device PollGroup должно сначала retire-ить все его незавершённые индивидуальные ProxyExt reads, а затем удалять scheduler registration.
- TCP Station теперь находит fallback ProxyExt, отменяет их MBAP transaction IDs, удаляет transaction correlation и завершает соответствующие Station point polls ошибкой до удаления scheduler group. Поздний MBAP response больше не может пройти в Station Point update после unregister.
- Это изменение ограничено detached fallback группами; обычные Device PollGroup и отдельные ProxyExt subscription semantics не ослаблены.
- Проверка компиляции и тестов не заявляется: локальные cargo/rustc отсутствуют; требуется CI на новом commit SHA.


## Дополнение: TCP unregister для обычного и detached Device PollGroup (28.12.2026)

- Niagara lifecycle unregister теперь retire-ит не только detached fallback ProxyExt reads, но и обычный Device PollGroup batch, если он находится in-flight.
- Для обычной группы Station удаляет span→poll и transaction→poll correlation, отменяет все активные MBAP transaction IDs и публикует ошибку завершения группового чтения до удаления scheduler registration.
- Для detached fallback отменяются все ожидающие ProxyExt transaction IDs, удаляются transaction correlation и закрывается fallback membership. Поздние MBAP frames не имеют активной привязки к удалённой группе/ProxyExt и не должны менять Station Point.
- Добавлен тест: detached PollGroup unregister во время активного MBAP ProxyExt read удаляет transaction correlation, очищает pending point batch, освобождает scheduler in-flight и переводит Station Point в Fault.
- Проверка теста требует запуска Rust toolchain/CI; результат исполнения пока не подтверждён.


## Дополнение: вывод активного Serial Device PollGroup без публикации позднего ответа (28.12.2026)

В AsyncSerialClientStationRuntime::unregister_scheduled_device_poll_group теперь обрабатывается и обычная привязанная Device PollGroup, а не только detached ProxyExt fallback. Если RTU/ASCII-запрос уже находится на физической полудуплексной линии, pending batch помечается retired, Station получает Fault, а текущий кадр дочитывается для сохранения границ протокола. После ответа следующий chunk не ставится в очередь, данные не публикуются в Station Point. При timeout/decode failure повторное завершение уже выведенной группы не выполняется.

Добавлен тест unregister_serial_device_poll_group_drains_current_frame_without_station_update: проверяет снятие scheduler in-flight, сохранение текущего serial request до ответа, отсутствие позднего значения в Point и сохранение Fault quality.

Проверки: исходники и тест добавлены в ветку; локальные cargo test/cargo check не запускались, так как в доступной среде отсутствует Rust toolchain. GitHub Actions для нового HEAD проверяются отдельно.


## Дополнение: отписка отдельного ProxyExt во время активного опроса TCP/Serial (28.12.2026)

Методы TcpClientStationRuntime::unregister_scheduled_proxy_poll и AsyncSerialClientStationRuntime::unregister_scheduled_proxy_poll теперь выводят из эксплуатации уже выполняющийся индивидуальный ProxyExt poll до снятия подписки. TCP удаляет весь логический MBAP batch, очищает transaction-to-poll корреляции и отменяет все sibling transaction IDs; Station получает Fault. Serial помечает текущий RTU/ASCII запрос retired, сохраняет его до полного приёма кадра для защиты полудуплексного framing, не запускает следующие chunks и не публикует поздние данные в Point.

Добавлены тесты unregister_tcp_proxy_poll_cancels_all_mbap_correlations и unregister_serial_proxy_poll_drains_current_frame_without_late_point_update. Проверки исходников и наличие тестов подтверждаются чтением файлов из ветки. Компиляция и исполнение cargo test не подтверждены: Rust toolchain в рабочей среде отсутствует.


### Дополнение: fencing запоздавших Discover callbacks (28.12.2026)

В `discovery.rs` исправлен порядок проверки положительного результата Host: если для Unit ID уже существует идентичное наблюдение, оно больше не позволяет принять запоздавший callback от другого Unit ID и обойти текущую in-flight lease. При активной lease результат обязан совпасть с ожидаемым Unit ID; несовпадение возвращает `ProbeResultUnitMismatch`, не меняя курсор, счётчик попыток и lease. Повтор идентичного результата после завершённой попытки остаётся идемпотентным. Добавлен тест `duplicate_evidence_cannot_acknowledge_or_bypass_another_unit_probe`. Это Station-side защита от stale Host callbacks; реальное выполнение TCP/Serial Discover probes и end-to-end Host acceptance остаются открытыми.


### Дополнение: Niagara Server FC23 Write/Read Multiple Registers (28.12.2026)

Перенесена серверная ветка FC23: `server_dispatch.rs` разбирает обе независимые области адресов и byte-count, `station_bridge.rs` валидирует полный диапазон записи по Station-owned Numeric Holding Register ProxyExt и формирует атомарную команду. Новый контракт `StationCommandAdmission::admit_write_read_batch` обязан вернуть readback из той же транзакции. Его default implementation fail-closed: пока конкретный Station adapter не реализует атомарную запись+чтение, запрос получает Modbus Server Device Failure, а не ложный ответ из устаревшей register memory. Добавлены тесты успешного контракта, отказа Station и malformed byte-count. FC23 end-to-end с реальным Station adapter и устройством ещё не подтверждён.


### Дополнение: проверочные сценарии Niagara FC20/FC21 File Record (28.12.2026)

- Для ModbusServerReadFileRequest / ModbusServerWriteFileRequest добавлены четыре Station-dispatch теста: чтение FC20 с проверкой sub-response framing; успешная FC21 compound-запись; отказ Station admission без изменения file image; ошибка позднего subrequest без частичного commit раннего subrequest.
- RecordingAdmission теперь фиксирует целый набор file-record writes и может имитировать отказ Station. Тесты проверяют, что FC21 сначала валидирует и staging-обрабатывает весь пакет, затем проходит единый admit_file_record_writes, и только после его успеха публикует изменённый file image.
- Коммит: eee3db020d4b7df1bfd44fd3231bac4e96173e3f.
- Это source-level тестовое покрытие, а не подтверждение успешного исполнения: локальный Rust toolchain недоступен; GitHub Actions для нового HEAD требуется проверить. Production Station File Manager adapter и физический controller acceptance остаются открытыми.


### Дополнение: TCP Slave lifecycle — socket timeout и connection limit (28.12.2026)

- В TCP Slave Host lifecycle добавлены два интеграционных теста на реальных loopback TCP-сокетах: idle timeout закрывает OS peer и Station session синхронно; maximumConnections=1 не допускает регистрацию второго peer в Station.
- Тесты проходят через Host pump → TcpServerStationRuntime, проверяя currentConnections и activeSessions после accept/expiry. Это закрывает важную границу Niagara BModbusTcpSlaveNetwork socket timeout / maximum connections между Host socket layer и Station session manager.
- Коммит: c0acf00c4d3589209d5e86100b03e09da666472a.
- Тесты добавлены, но не исполнены: Rust toolchain локально отсутствует; workflow для HEAD требуется проверить. Физическая проверка с внешним Modbus TCP master остаётся отдельной acceptance-задачей.


### Дополнение: Niagara client File Record message codecs (28.12.2026)

- В `niagara.zip` повторно открыт `modbusCore-rt.jar`; `javap -p -c` выполнен для `ModbusReadFileRequest` и `ModbusWriteFileRequest`.
- `protocol.rs` получил `FileRecordReadRequest` (FC20) и `FileRecordWriteRequest` (FC21), точные поля reference type `0x06`, file number, start record, record length, RTU CRC, ASCII LRC/CRLF, TCP MBAP length и response-size calculations по Java bytecode.
- FC20 ответ проверяет Unit ID, function, внешний byte count, reference type, subrecord byte count и ожидаемую длину данных. FC21 проверяет полное эхо записи; запись с несовпадающими байтами не считается успешной.
- Добавлены тесты FC20/FC21 для RTU/TCP/ASCII кодирования, FC20 ответа, FC21 echo и некорректных размеров. Эти тесты добавлены, но не исполнены: Rust toolchain в среде недоступен.
- Ограничение: новые codecs пока не подключены к TCP/RTU client session queue/response correlation; это следующий участок, а не готовая клиентская File Record функция.

## Дополнение: Server File Manager / String Record lifecycle (28.12.2026)

- Добавлен `file_manager.rs` — Station-owned Rust lifecycle для Niagara `BModbusServerStringRecord`: список записей, создание и удаление компонента вместе с FC20/FC21 backing image.
- Создание проверяет ненулевую длину, границы адресного диапазона, пересечения диапазонов внутри одного File Number и не публикует частичный результат.
- Изменение Input возвращает фиксированный write intent; фактическое состояние Output/`writeSuccessful` меняется только после подтверждения завершения записи вызывающей стороной после Station admission.
- Intent содержит revision; изменение Input повышает revision, поэтому поздний ACK старого значения отклоняется.
- Удалённая FC21 запись проходит через staging-копию `ServerDeviceMemory`, обновляя raw file image и связанный String Record одной транзакцией.
- Добавлены unit tests для create/remove, overlap rejection, input→admission intent→ACK, stale ACK fencing и FC21→String Record sync.
- Ограничение: модуль предоставляет Station API, но ещё не подключён к HTML5 File Manager view и реальному persistence transaction store. Тесты добавлены, но не заявляются как выполненные: локальный cargo/rustc отсутствует; CI нужно проверить по новому HEAD.


### Дополнение: String Record property replacement

- Добавлен атомарный `replace_string_record`: перенос File Number/Record range, изменение длины, padding и `writeOnInputChange`.
- Существующие выходные байты сохраняются в пределах новой ёмкости; расширение заполняется повторяющимся padding pattern либо нулями. Старый FC20/FC21 диапазон удаляется только в staged-копии, новый компонент и backing image публикуются вместе.
- Исправлена проверка диапазона замены: прежний диапазон исключается из self-overlap и duplicate проверки, остальные пересечения остаются запрещены.
- Добавлен тест замены свойств с переносом диапазона и сохранением содержимого.


### Интеграция File Manager в ServerUnitDevice

- `ServerUnitDevice` теперь предоставляет Station API для create/remove/replace String Record, подготовки revision-fenced Input write intent, подтверждения ACK и применения remote FC21 image.
- API работает с памятью конкретного Unit ID; записи разных устройств не смешиваются. Существующие методы совместимости сохранены.
- Admission по-прежнему остаётся обязанностью Station dispatcher/команды: метод завершения input write вызывается только после допуска и подтверждения транспорта.

### Дополнение: Async Serial Host Discover timeout acceptance test (28.12.2026)

- Добавлен отдельный Host-level regression test `host_service_discovery_retires_serial_silence_and_finishes_scan`: физический порт возвращает WouldBlock и не отвечает на RTU-запрос; следующий Host pump после request timeout переводит Unit ID в no-response evidence, снимает in-flight lease и завершает однопозиционный Learn scan без ложного создания устройства.
- Тест дополняет loopback response test: теперь на уровне Serial Host проверяются обе ветви Discover — корректный RTU response и отсутствие ответа/timeout.
- Источник: `serial_host_lifecycle.rs`; исполнение теста пока не подтверждено, так как локальный Rust toolchain недоступен и GitHub Actions для проверяемого HEAD не вернул runs.

### Discover → Device Manager import transaction (28.12.2026)

- Добавлен `DiscoveryImportMode::{Append, ReplaceExisting}` и `commit_discovered_device_import()` в `discovery.rs`: завершённые observations проходят через существующий `DeviceCreatePlan` и batch commit канонического Modbus Station tree.
- Append сохраняет уже существующие устройства и добавляет только выбранный набор результатов Learn.
- ReplaceExisting собирает устройства только внутри указанного Device Manager subtree и выполняет замену на клоне Station tree; live tree заменяется только после успешных удаления и создания. Ошибка валидации/коммита не оставляет частичную замену.
- ReplaceExisting не удаляет устройство с дочерними Point Manager extensions: такие устройства отклоняются с `DeviceHasChildren`, чтобы не осиротить ProxyExt/точки. Сначала требуется отдельное явное отсоединение точек.
- Пустой результат Discover является no-op даже в режиме ReplaceExisting и никогда не трактуется как команда удалить все устройства.
- Добавлены тесты Append, Replace, отказа Replace при дочерних extensions и пустого Replace no-op. Это Station tree transaction; persistence/API/UI integration и исполнение тестов ещё не подтверждены.


### Дополнение: Niagara client File Record FC20/FC21 в TCP session (28.12.2026)

- `TcpClientSessionManager` получил отдельные pending-типы FC20 Read File Record и FC21 Write File Record; оба используют общий MBAP transaction allocator и общую таблицу pending requests; до выделения ID проверяется Unit ID устройства, а после успешной проверки ответа ID снимается и из session pending, и из общего transport allocator.
- FC20 ответ проверяется по исходному запросу: transaction ID, protocol ID, MBAP length, Unit ID, function code, reference type 6, внешний и внутренний byte count и точная длина record data.
- FC21 считается завершённой только после полного эха исходного file/reference/range/data payload. Некорректный запрос снимает выделенный transaction ID и не оставляет pending-запись.
- Добавлены session regression tests: успешная FC20 корреляция/ответ TCP и RTU, FC21 full-echo TCP и ASCII, отсутствие утечки transaction при invalid request, отказ чужого Unit ID, совместимость с Niagara `disableTransactionIdCheck` и serial CRC failure retirement.
- Это перенос TCP client session layer. TCP и serial RTU/ASCII Station entry points теперь используют общие session completion paths; интеграция с persistence-backed String Record command lifecycle и реальное устройство остаются следующими участками.
- Тесты добавлены, но не исполнены: локальный Rust toolchain недоступен; CI для нового HEAD требуется проверить.


### Дополнение: безопасное восстановление Niagara Server File Manager из persisted snapshot (28.12.2026)

- `ServerDeviceMemory::from_ranges_with_persisted` теперь валидирует FC20/FC21 File Record image до публикации восстановленного Station device.
- Проверяется ненулевая чётная длина каждого raw record, граница адреса последней записи (без wrap за 65535), отсутствие пересечений диапазонов одного File Number.
- Для каждого `ServerStringRecordState` требуется ровно соответствующий backing `ServerFileRecord`: File Number, Start Record, Record Length и байты должны совпасть. Отсутствующий, устаревший или несовместимый образ отклоняется.
- Добавлены regression tests на успешное восстановление, нечётную длину, overlap, отсутствующий image, stale bytes и переполнение последнего record address.
- Проверка выполняется до присваивания file/string коллекций live memory; ошибка не возвращает частично восстановленный Station device.
- Тесты добавлены, но не исполнены: Rust toolchain локально недоступен; CI для нового HEAD требуется проверить.


### Дополнение: Niagara File Manager Station read/query API и закрытие обходного ACK пути (28.12.2026)

- `StationFileManager::get/list/read` дают Station API для чтения String Record descriptor и FC20 raw File Record bytes по File Number + Start Record.
- `ServerUnitDevice` публикует `get_string_record`, `list_string_records` и `read_file_records`; все операции адресованы памяти конкретного Unit ID, а не общей сетевой памяти.
- Удалены старые `ServerDeviceMemory::set_string_record_input/complete_string_record_write` и соответствующие `ServerUnitDevice` wrappers. Они позволяли завершить запись только по File Number/Start Record/bytes, без revision token, и обходили stale-ACK fencing.
- Единственный Station write lifecycle для String Record Input теперь: `prepare_string_record_input_write` → `FileRecordWriteIntent` → обычная Station admission/transport → `complete_string_record_input_write(intent)`. Поздний ACK с предыдущей revision отклоняется.
- Добавлены тесты поиска descriptor, чтения точного FC20 диапазона и отказа чтения вне backing range.
- Существующие прямые протокольные методы `read_file_records/write_file_records` на `ServerDeviceMemory` остаются частью серверного FC20/FC21 dispatcher; удалён именно небезопасный обход component input ACK lifecycle.
- Тесты добавлены, но не исполнены: локальный Rust toolchain недоступен; CI для нового HEAD должен быть проверен отдельно.


### Дополнение: Niagara Point Manager Replace Existing — защита границ устройства (28.12.2026)

- Перенесено и закреплено правило владения: `BModbusPointManager` может заменять только ProxyExt дочерние элементы своего Point Device Extension, а не одноимённые proxy в соседнем устройстве той же сети.
- `commit_point_learn` теперь перед удалением проверяет, что каждый удаляемый proxy — непосредственный child `parent_id` из Learn plan. Ошибка `WrongProxyParent` прерывает транзакцию до мутации.
- Добавлен регрессионный тест `niagara_learn_replace_cannot_delete_proxy_from_another_device`: попытка передать proxy соседнего устройства отклоняется, дерево остаётся идентичным исходному.
- Это закрывает опасный сценарий Replace Existing, когда глобальный поиск ID мог удалить ProxyExt из другого устройства. Append и успешный Replace сохраняют прежнюю семантику.
- Проверки после переноса пока не исполнены: Rust toolchain в рабочей среде недоступен; ожидается GitHub Actions для PR #288.


### Дополнение: Niagara Device Manager — удаление только из выбранной сети (28.12.2026)

- `commit_device_removal_batch` теперь принимает `parent_id` выбранного Device Manager и до удаления проверяет, что каждый выбранный device является непосредственным child этой сети/папки.
- Добавлена ошибка `WrongDeviceParent` и регрессионный тест `device_manager_cannot_remove_same_kind_device_from_another_network`.
- Это предотвращает удаление устройства того же типа из другой сети при передаче чужого ID в batch; проверка всех строк выполняется до изменения дерева.
- Сигнатура commit API изменена, старые внутренние тестовые вызовы переведены на обязательный parent ID.
- Cargo fmt/test/Clippy ещё не выполнены; запуск CI для нового commit пока не подтверждён.


- Уточнение проверки Device Manager: отсутствующий ID сохраняет отдельную ошибку `UnknownDevice`, неверный тип — `WrongDeviceKind`, и только существующий device правильного типа, принадлежащий другой сети/папке, получает `WrongDeviceParent`. Проверка выполняется по снимку непосредственных children до удаления.


## Дополнение: Niagara BModbusClientStringRecord — FC20/FC21 lifecycle в Rust (28.12.2026)

- Добавлен `client_string_record.rs`: Station-owned runtime для Niagara Client String Record.
- Перенесены свойства Input/Output, File Number / Start Record / Record Length, Padding, Write On Input Change, отдельные Read/Write communication status и временные отметки successful/failed операций.
- `prepare_read()` формирует FC20 request; `complete_read()` принимает только FC20 decoded response и проверяет точную длину fixed-width image.
- Изменение Input увеличивает revision; при Write On Input Change создаётся FC21 intent. Явный `prepare_write()` доступен независимо от этого флага.
- FC21 ACK принимается только при совпадении текущей revision и полном совпадении echo с отправленными bytes; устаревший ACK не меняет Output/статус.
- Padding использует общий Niagara byte-pattern encoder; Output bytes сохраняются без потери, текстовое представление отдельно (концевые NUL удаляются только в display string). Длина ограничена 1..122 регистрами, чтобы каждый сформированный FC21 write укладывался в wire limit.
- Добавлены 7 unit tests: read/output/timestamp, auto-write и repeating padding, точный FC21 echo, revision fencing, explicit write, граница FC21 122 регистра и независимые read/write failure status.
- Это перенос Station lifecycle и request contracts; физический Host I/O, подключение UI и acceptance на реальном Modbus устройстве остаются отдельными этапами. Тесты в этой среде не запускались (локальный Rust toolchain недоступен; GitHub Actions для нового HEAD ещё не подтверждены).


### Дополнение: Niagara Client String Record — привязка FC20/FC21 к TCP и Async Serial Station (28.12.2026)

- В `TcpClientStationRuntime` добавлены `queue_client_string_record_read/write`: методы принимают Station-owned `ClientStringRecordRuntime` или revision-fenced `ClientStringRecordWriteIntent` и передают сформированный запрос в существующий MBAP session manager.
- В `AsyncSerialClientStationRuntime` добавлены аналогичные методы; FC20/FC21 идут по единственной RTU/ASCII half-duplex очереди без параллельного обходного транспорта.
- FC21 intent клонируется только как immutable request payload; revision остаётся у Station model и используется при `complete_write`. Подтверждение по-прежнему требует полного FC21 echo и актуальной revision.
- Коммиты: `a3b057c36fe0810393c86c3c36eedd5878a0036b` (TCP), `aab42b3e2f63083846c917db711d1d4b7a3bc6ae` (Async Serial).
- Ограничение проверки: новые методы закоммичены, но тесты/сборка/rustfmt/Clippy не запускались; локальный Rust toolchain недоступен. Не заявляется E2E приёмка на физическом контроллере.
- Следующий незакрытый участок: привязать FC20/FC21 decoded completion и timeout retirement к конкретному экземпляру String Record в каноническом Station manager, включая остановку/перезапуск и отмену устаревших pending операций.

### Дополнение: Niagara Client String Record — Station operation manager (28.12.2026)

- Добавлен `ClientStringRecordManager`: единый Station registry записей и in-flight FC20/FC21 операций поверх TCP MBAP и serial RTU/ASCII transport.
- `begin_read/begin_write` связывают уникальный Station operation token с точным компонентом; `complete` направляет decoded response обратно именно этой записи, а `fail` фиксирует раздельный read/write communication status и failed timestamp.
- На одну запись разрешена только одна незавершённая операция; удаление занятой записи запрещено. Дубли operation token и неизвестные record IDs отклоняются.
- FC21 intent дополнительно сверяется с revision и Unit ID / File Number / Start Record / Record Length компонента, поэтому публичный intent нельзя перенаправить на чужой файл или устройство.
- Полученный ответ или timeout/failure удаляет pending token даже при ошибке проверки/устаревшей revision: consumed response не оставляет ложную in-flight операцию. `cancel/cancel_all` дают безопасное снятие pending при Stop, удалении устройства или смене generation без ложного ACK.
- Добавлены 4 manager tests: адресная доставка FC20, revision fence FC21, timeout + Stop cancellation, блокировка параллельной операции/удаления занятой записи.
- Модуль экспортирован из crate `lib.rs`. Это транспортно-независимый Station lifecycle contract; автоматическая подписка manager на callbacks конкретного TCP/serial Host и реальный timeout scheduler ещё требуют интеграции. Тесты пока не запускались: локальный Rust toolchain недоступен, CI нового HEAD не подтверждён.
### Дополнение: Client String Record — привязка Station manager к TCP и Async Serial queue (28.12.2026)

- `TcpClientStationRuntime` получил `queue_managed_client_string_record_read/write`: manager создаёт pending operation, запрос проходит через общий MBAP session allocator, наружу возвращаются Station operation token + MBAP transaction ID + frame.
- `AsyncSerialClientStationRuntime` получил такие же managed entry points поверх единственной RTU/ASCII очереди; наружу возвращаются operation token + frame, без параллельного serial транспорта.
- Если queue не принимает запрос (не подключён TCP, serial занят, ошибка кодирования), Station manager token немедленно отменяется — зависшая in-flight запись не остаётся.
- Ошибки manager проброшены в `TcpClientStationError` и `SerialClientStationError`. После ответа Host вызывает `ClientStringRecordManager::complete(operation_token, decoded_response, now_ms)`; timeout/Stop закрываются `fail/cancel/cancel_all` с тем же token.
- Это уже связанный Station queue → transport request → Station operation token → component completion contract для обоих транспортов. Автоматический callback dispatch из Host receive loop и реальная приёмка на контроллере ещё не подтверждены; тесты не запускались.
### Дополнение: точная маршрутизация FC20/FC21 transport callbacks (28.12.2026)

- В `ClientStringRecordManager` добавлен `ClientStringRecordTransportKey`: TCP correlates by MBAP Transaction ID, serial by active Unit ID (одна физическая half-duplex операция).
- TCP/serial Station queue теперь сразу связывает принятый запрос с operation token; при отказе bind/queue token снимается, TCP transaction дополнительно отменяется в allocator.
- `complete_tcp/complete_serial` маршрутизируют ответ к точному String Record; `fail_transport` закрывает timeout/transport failure; `cancel/cancel_all` удаляют transport mapping вместе с pending operation.
- Добавлен тест точной доставки TCP и serial completion в один Station manager. Менеджер остаётся единственным владельцем component state; Host должен вызывать эти методы при drain соответствующих completion queues/timeout notifications. Автоматический drain callbacks в Host lifecycle пока не подтверждён.
- Проверены исходники и наличие методов/экспортов через GitHub fetch. Cargo tests, Clippy, rustfmt и hardware acceptance не запускались; CI на новом HEAD проверяется отдельно.

### Дополнение: Niagara Client String Record — автоматический TCP/Serial completion dispatch (28.12.2026)

- В первой реализации dispatcher использовал общие MBAP/Unit-ID transport keys. При проверке нескольких сетей обнаружен риск коллизии одинаковых MBAP Transaction ID на разных TCP-сокетах и одинаковых Unit ID на отдельных RS-485 портах.
- Исправлено: TCP correlation теперь хранится в конкретном TcpClientStationRuntime (Transaction ID → operation token), serial correlation — в конкретном AsyncSerialClientStationRuntime (одна операция на физическую half-duplex session). Manager остаётся владельцем record state; runtime лишь выбирает token и вызывает complete/fail.
- Добавлены receive/timeout entry points для TCP и per-byte RX/timeout entry points для serial. Отдельные cancel методы снимают pending при TCP disconnect/Stop и serial teardown; TCP framing/correlation error переводит managed операции этой сессии в failure, а не оставляет их pending.
- Общие complete_tcp/complete_serial/fail_transport API сохранены как вспомогательные transport helpers; managed Station queues используют session-scoped correlation maps.
- Добавлены regression tests для TCP FC20 successful receive, TCP timeout/failure timestamp и Serial RTU FC20 successful receive. Эти тесты фиксируют автоматическое обновление правильной Station String Record без ручного вызова complete.
- Коммиты: 8cc332ad (manager transport ownership), 272653eb и 028e0725 (TCP receive/timeout dispatch + tests), 371cf92f, 0827329c и 42b9422b (Serial dispatch + test timestamp correction).
- Ограничения: Host lifecycle должен вызывать новые manager-aware wrappers при TCP reconnect/disconnect/Stop и serial reconfiguration/Stop; старые низкоуровневые методы без manager оставлены для совместимости и не могут сами изменить Station component state. Cargo test, rustfmt, Clippy и физическая приёмка пока не запускались; локальный Rust toolchain недоступен.

- Дополнительно добавлены FC21 integration regressions: полный MBAP echo в TCP и полный RTU echo в Serial автоматически закрывают revision-fenced operation и обновляют Output/success timestamp. Serial test вычисляет время завершения из фактической длины wire frame, не предполагая фиксированный размер FC21 payload.


### Уточнение: изоляция managed String Record операций между физическими сессиями (28.12.2026)

- TCP correlation хранится в конкретном TcpClientStationRuntime, serial correlation — в конкретном AsyncSerialClientStationRuntime. Это устраняет зависимость от глобальной уникальности MBAP Transaction ID и Unit ID при нескольких TCP соединениях и отдельных RS-485 buses.
- Добавлены методы отмены managed operation tokens при TCP disconnect/Stop и serial teardown. TCP receive framing/correlation error помечает managed операции этой сессии как failed.
- Дополнительно проверено: PR #288 содержит Modbus Rust crate, его Niagara ledger/architecture docs и общий engineering-tree файл; BACnet исходники не добавлялись в PR diff.
- Коммиты session-scoped routing: 3fbc3aeb (TCP), 3cc8558f (Serial).
- Тесты FC20/FC21 покрывают successful response dispatch и TCP timeout path. В этой среде Rust toolchain отсутствует, поэтому cargo test/fmt/clippy не запускались; GitHub Actions для HEAD пока не создаёт runs.
- Добавлены отдельные multi-session regressions: две TCP Station sessions с одинаковым MBAP Transaction ID обновляют разные записи; два физических Serial sessions с одинаковым Unit ID также маршрутизируются независимо. FC21 TCP/RTU exact-echo tests проверяют полный write ACK.
- Дополнительные коммиты: 0de6e846 (TCP multi-session test), 15ca0123 (Serial multi-bus test), ac1489bf (TCP reconnect/config lifecycle), e8cf326a (Serial Stop/config lifecycle), 95cc8c34 (serial decode-error retirement), 2404ef8f (перенос TCP test module за пределы impl и исправление области видимости imports).

- Последние lifecycle regressions: Stop на TCP session и Stop на Serial session отменяют только локальную managed operation и очищают Station manager без ложного ACK. Добавлены проверки multi-TCP/multi-RS-485 с одинаковыми transport IDs. Коммиты: 2404ef8f (TCP test module placement), 06bc0bd4 (borrow-safe reconnect outcome), 97c7e45a / 34089643 / 1c66058c (FC21 fixtures), ac1489bf / e8cf326a / 95cc8c34 (lifecycle + serial decode failure), 0de6e846 / 15ca0123 (multi-session), 653890e3 / 96d0aa7c (Stop regressions).


### Повторная инвентаризация реальных Java source и Niagara Modbus bytecode (28.12.2026)

- Повторно распакованы и рекурсивно просмотрены пользовательские niagara.zip, tridium.zip, javadoc.zip, lib.zip, lib(1).zip, docs.zip, etc.zip, cleanDist.zip, IQVISION2.30.ZIP, IQVisionКурс-20261109T152436Z-1-001.zip, jre.zip, JxBrowser.zip, palette.zip, px.zip, LEGACY_TREND_DRIVER.ZIP, а также доступные program-rt.jar, program-wb.jar, workbench-wb.jar, kitControl-*, kitPx-wb.jar, box-rt.jar, gx-*.
- Рекурсивный обход 181 ZIP/JAR containers дал 91 вхождение .java (87 различных source paths): 21 Analytics source в docSourceAnalytics-doc.jar, 64 сторонних jTDS source в etc/sources/jtds-sources.jar, 2 JAXB source в tools.jar (дублируются в трёх поставках). Modbus Java source среди них нет; сторонние jTDS/JAXB/Analytics файлы не переносим в Modbus.
- В niagara.zip обнаружены 11 отдельных Modbus JAR и 157 .class entries: modbusCore-rt.jar (95), modbusCore-wb.jar (19), modbusTcp-rt.jar (11), modbusTcpSlave-rt.jar (8), modbusSlave-rt.jar (7), modbusAsync-rt.jar (6), modbusTcp-wb.jar (4), modbusTcpSlave-wb.jar (2), modbusSlave-wb.jar (2), modbusAsync-wb.jar (2), modbusTcpSlaveMigrator-wb.jar (1). Это основной runtime/UI bytecode scope; классы анализируются через javap -p -c и сопоставляются с Javadoc.
- Для BModbusClientExceptionStatus проверены Java bytecode signatures: enabled, faultCause, pollFrequency, bytesReturned, lastSuccessfulRead, lastFailedRead, readStatus, out, bit0..bit15, action poll. FC07 Station integration добавлена в TCP и Async Serial runtime: компонент хранится по Station device ID, response применяется только к нему; TCP receive_at/expire_timeouts и Serial receive_byte/expire_timeout — те же entry points, которые вызывает Host lifecycle/adapter, автоматически обновляют компонент. Timeout сохраняет последнюю достоверную bit image и выставляет failure status.
- Новые regression tests: TCP FC07 exact component response + receive timestamp/bit map и timeout сохранения last-good bits; Serial RTU FC07 exact component response + timestamp/bit map и timeout через тот же expire_timeout, который вызывает SerialHostAdapter. ExceptionStatusRuntime::fail_timeout добавлен отдельно. Исполнение тестов пока не подтверждено.
- Source/bytecode inventory не означает, что весь Niagara функционал уже перенесён: UI Device/Point Manager и periodic PollFrequency scheduling остаются отдельными задачами. Rust toolchain в этой среде отсутствует; новые tests добавлены, но не исполнялись.
- Коммиты FC07 Station integration: c8095822 (timeout state), 071cc4f0 / 18627fd6 / 673173e5 (TCP Station response/timeout/test), b1febc39 / d0be6ed9 / 9d759212 / cc1967f0 (Serial Station response/error/Host timeout/test).
- Контрольный повтор после добавления в scan security.zip и трёх AVIC recovery/persistence ZIP: 181 containers, 91 Java entries, 87 distinct source paths; новых Java source и Modbus .java не появилось.


### Дополнение: Niagara Preset Component — fail-closed расчёт абсолютного адреса (28.12.2026)

- В `PresetAddressState::update` устранено опасное поведение: ошибочный Device Base Address больше не превращается в ноль через `unwrap_or(0)`, а переполнение `start + base` больше не заворачивается через `wrapping_add`.
- При невалидном base/start или integer overflow компонент переводится в Fault, предыдущий абсолютный адрес не подменяется и `checked_start_address` запрещает запись. Валидное обновление пересчитывает адрес и снимает прежний address fault.
- Добавлены три регрессионных теста: невалидная база, переполнение без wraparound и восстановление после валидной базы.
- Коммит: `dd35de033199f4743a3a6faa7afd9f9891c68edb`.
- Тесты добавлены, но не исполнены: Rust toolchain в текущей среде недоступен. Требуется Cargo CI на актуальном HEAD; успешная сборка не заявляется.


### Дополнение: Niagara Server String Record — защита revision fencing от переполнения (28.12.2026)

- Для серверного `BModbusServerStringRecord` введён явный `ServerMemoryError::RevisionExhausted`; операции больше не используют wraparound revision-счётчика.
- `ServerStringRecordState::complete_write` и `apply_remote_bytes` проверяют следующий revision до изменения содержимого.
- `StationFileManager::set_input` теперь staged/transactional: при исчерпании revision входное значение не публикуется частично. `replace_string_record` также проверяет revision до замены компонента.
- В FC21 пути `ServerDeviceMemory::write_file_records` следующий revision проверяется до изменения file image; File Manager уже выполняет remote FC21 через clone-and-commit, поэтому ошибка оставляет и компонент, и wire image без изменений.
- Добавлены три регрессионных теста: exhaustion при input update, remote FC21 и замене компонента; все проверяют неизменность памяти при отказе.
- Коммиты: `24a7ab7a` (server guard), `4bc37861` (transactional File Manager), `53ec6066` (tests), `94382f35` (Display arm correction).
- Проверка исходников выявила и исправила ошибку match-arm в Display до завершения работы. Cargo/rustfmt/Clippy по-прежнему не запускались: успешная компиляция не заявляется.

### BModbusClientExceptionStatus — PollFrequency в едином Station Scheduler (28.12.2026)

- `register_scheduled_exception_status_poll` / `unregister_scheduled_exception_status_poll` добавлены в TCP и Async Serial Station runtime. Компонент регистрируется по собственному Station ID, Unit ID и Niagara `PollRate` (Fast/Normal/Slow); duplicate pollable IDs отклоняются.
- `schedule_due_proxy_poll` теперь dispatch-ит FC07 из того же `StationPollScheduler`, что и Device PollGroup/ProxyExt. TCP использует общую MBAP transaction lane, Serial — строго один запрос на физическую шину.
- Scheduler lease освобождается только после полного ответа или timeout. TCP partial MBAP frame не завершает poll преждевременно. Для нормального цикла соблюдается настройка Fast/Normal/Slow и rebuild rate buckets.
- Stop, TCP disconnect/receive failure, serial decode failure, serial receiver reconfiguration и component unsubscribe закрывают pending FC07 без ложного ACK, сохраняют last-good bit image, выставляют fault и возвращают/снимают scheduler lease. Удаление одного Serial компонента отменяет только его request и не останавливает физическую шину.
- Regression tests добавлены на TCP и Serial: scheduled response, timeout, cadence, partial TCP frame, Stop и unsubscribe. Совокупно FC07 Station tests в этих двух файлах проверяют точную адресацию компонента, response timestamps, status bits, timeout, PollFrequency и lifecycle. Тесты не запускались: доступный GitHub workflow пока не создал run; локальный cargo/rustc отсутствует.
- Полный повторный обход загруженных библиотек (29 уникальных top-level ZIP/JAR по SHA-256, 181 вложенный/верхнеуровневый контейнер) подтвердил 91 `.java` entry и 87 различных source paths. Единственные source sets — Analytics (21), jTDS (64), JAXB (2; повторяются в трёх поставках). Ни Modbus, ни BACnet `.java` source в комплектах не найдено; Modbus implementation reference остаётся 11 Niagara Modbus JAR / 157 class entries + Javadoc. Дубликаты архивов не считаются отдельными уникальными top-level файлами.


### Дополнение: Niagara Modbus TCP Slave — нулевой Socket Timeout на уровне session manager (28.12.2026)

- По bytecode-инвентарю `BModbusTcpSlaveNetwork` содержит `getSocketTimeoutInMillis/setSocketTimeoutInMillis`; TCP server session manager уже отвечает за per-socket idle lifecycle.
- Закрыл расхождение: `TcpServerSessionManager::expire_idle(now, 0)` теперь сам возвращает пустой список и сохраняет все сессии. Ранее только Station wrapper трактовал 0 как disabled; прямой manager API мог немедленно закрыть все peers при timeout=0.
- Добавлены regressions: нулевой timeout при большом времени не удаляет peer; ненулевой timeout удаляет только сессию, достигшую idle deadline; Station runtime сохраняет согласованность active sessions и currentConnections.
- Коммит: `210ec214`.
- Проверено чтением изменённого исходника и тестов через GitHub. Cargo test/fmt/Clippy и host-level socket acceptance ещё не выполнялись; CI для нового HEAD проверяется отдельно.

### BModbusClientExceptionStatus — точная семантика enabled/subscribed/stopped из bytecode (28.12.2026)

- `javap -p -c` по реальному `modbusCore-rt.jar` подтвердил: `changed(enabled)` вызывает `BStatus.makeDisabled(currentStatus, !enabled)`; это BIStatus disabled flag, а не изменение `readStatus` (BCommStatus). Ранее Rust setter смешивал эти два статуса; исправлено отдельным `component_disabled`, `set_enabled()` теперь меняет только enabled/BIStatus flag и не затирает readStatus.
- Java `subscribed()` проверяет `isRunning()` и подписывает компонент в `BBasicNetwork.getPollScheduler()`; `unsubscribed()` снимает его с того же scheduler; `stopped()` вызывает `unsubscribed()` с безопасным подавлением исключения. Rust Station register/unregister/Stop lifecycle и общий PollScheduler теперь покрывают эти переходы.
- `changed(status)` синхронизирует Down/Fault/Disabled-флаги родительского BIStatus с дочерними `BStatusValue` (Out и Bit0..Bit15). Сырые значения Out/BitN и Modbus `readStatus` уже представлены; полноценная выдача отдельных дочерних BStatus flags через Station/HTML binding остаётся отдельной интеграционной задачей.
- Добавлен regression test: disabled блокирует FC07 request, toggling обратно разрешает poll, а независимый readStatus и last-good data сохраняются.

- Дополнительно перенесена ветка `changed(status)`: Rust `ExceptionStatusChildFlags` хранит Down/Fault/Disabled родительского BIStatus и отдаёт единый snapshot для `Out` + `Bit0..Bit15`; `set_enabled` переключает только Disabled и не меняет `readStatus` или последние считанные биты. Тип экспортирован из crate. Добавлен отдельный тест на наследование Down/Fault/Disabled всеми child values.
- TCP и Serial Station получили `set_exception_status_enabled`: disabled снимает pollable из due dispatch, enable повторно ставит его в Niagara dibs LIFO; обновление компонента синхронизирует его `enabled` с scheduler. Добавлены отдельные TCP/Serial tests на disable → no FC07 → enable → immediate scheduled FC07.


### Дополнение: Niagara Preset Coils/Registers — последовательная очередь для Async Serial (28.12.2026)

- Перенесён serial-side batch cursor для Niagara preset операций: `SerialPresetBatch` принимает рассчитанные `WriteRequest`, проверяет непустой пакет и единый Unit ID, хранит позицию следующего запроса.
- `queue_next()` отправляет только один кадр через `AsyncSerialClientSession::queue_write`; индекс продвигается только после успешной постановки. Пока предыдущий запрос не снят ответом/отменой, повторная постановка возвращает `RequestAlreadyPending` и не теряет следующий элемент.
- Добавлены constructors `from_coils`, `from_registers`, `from_numeric`: используют Niagara address-state проверки, byte-order/типизацию и FC05/FC15/FC06/FC16 splitting из `preset.rs`. Это не обходит single-flight правило физической RS-485 шины.
- Экспортированы `SerialPresetBatch` и `SerialPresetBatchError`.
- Добавлены тесты на последовательную постановку, сохранение cursor при занятой шине, завершение пакета и отказ от пустых/смешанных Unit ID.
- Коммиты: `e4edcf76` (serial batch cursor), `c57b180e` (tests), `23ebff7c` (crate exports).
- Тесты добавлены, но не исполнены: локальный Rust toolchain недоступен. Требуется Cargo CI на актуальном HEAD; компиляция/Clippy/rustfmt не заявляются.

- Дополнительно `AsyncSerialClientStationRuntime::queue_preset_batch` подключает курсор к Station-owned session и учитывает каждый реально поставленный кадр в device diagnostics; API не отдаёт пачку кадров для одновременной отправки. Коммит: `c4e754ce`.
- `ExceptionStatusRuntime` теперь хранит саму Niagara property `poll_frequency` (default Normal); Station `set_exception_status_poll_frequency` синхронно перестраивает Fast/Normal/Slow bucket, а register сохраняет выбранную частоту в компоненте. Добавлены TCP/Serial regression tests на изменение Normal → Fast и новый интервал следующего цикла.

### BModbusClientDevice.changed() — updateProxyPointSubscriptions (28.12.2026)

- По bytecode `BModbusClientDevice.changed()` при изменении `inputRegisterBaseAddress`, `holdingRegisterBaseAddress`, `coilStatusBaseAddress`, `inputStatusBaseAddress` и `devicePollConfig` вызывает `updateProxyPointSubscriptions()`; та обходит все child points и вызывает `BModbusClientProxyExt.adjustPollSubscription()`.
- Rust `StationModbusBridge::rebuild_all_client_proxy_subscriptions()` теперь делает такой же проход по всем зарегистрированным child ProxyExt и повторно вычисляет PollGroup assignment через канонические Station PollSpans.
- TCP и Async Serial Station получили `set_device_poll_spans_and_rebuild_proxy_subscriptions()`. Изменение spans отклоняется, если старые point/device read batches ещё in-flight; иначе spans применяются и все ProxyExt assignments пересчитываются одной Station операцией.
- Добавлены TCP и Serial tests: точка изначально individual PointPoll, после изменения PollSpans становится членом DevicePollGroup с корректным span index. Обновление не смешивает протоколы и не затрагивает BACnet.


### Дополнение: BModbusClientExceptionStatus — Station child-property snapshot для HTML bindings (28.12.2026)

- Добавлен `ExceptionStatusChildrenSnapshot`: согласованный снимок Niagara `Out` + `Bit0..Bit15`, родительских `Down/Fault/Disabled` flags и `bytesReturned`.
- `Option` для Out и массива битов сохраняет различие между «FC07 ещё ни разу не прочитан» и валидным нулевым словом; ранее UI мог бы принять отсутствие данных за 0.
- TCP и Async Serial Station runtime получили `exception_status_children(device_id)` — read-only API для привязки дерева/Property Sheet/HTML без доступа к внутреннему состоянию компонента.
- Snapshot экспортирован из crate. Добавлены unit test на unread/валидное значение и TCP/Serial Station tests на передачу значений и inherited flags.
- Коммиты: `db584e7d` (snapshot model), `ed113781` (TCP Station API), `206bd523` (Serial Station API), `beaf5861` (crate export), `4ae3c788` / `ce78fbb4` (Station tests).
- Тесты добавлены, но не исполнены: на текущий HEAD workflow run не создан; локальный Rust toolchain недоступен. Компиляция и CI не заявляются.

### BModbusClientProxyExt — changed(dataAddress), started/subscribed/stopped (28.12.2026)

- `StationModbusBridge::update_client_proxy_config()` портирует Niagara address-change lifecycle: снимает прежнее writable ownership, заменяет каноническую конфигурацию, заново валидирует адрес/коллизию, восстанавливает прежнее состояние подписки и пересчитывает PollGroup key. `readReset()`-эквивалент применяется только при валидной новой конфигурации.
- При duplicate writable address новая ProxyExt переводится в Fault/configFault, прежний владелец регистра остаётся единственным владельцем, last-good value сохраняется; после изменения на свободный адрес proxy может восстановиться и зарегистрировать новый writable owner.
- TCP и Async Serial Station получили явные `start_client_proxy`, `subscribe_client_proxy`, `stop_client_proxy`, `update_client_proxy_config`; wrappers используют именно Station-owned `ClientDeviceRuntime.writable_addresses`, а не отдельный временный runtime.
- Исправлен `ProxyRuntime.start`: при повторном старте пересчитываются `config_fault` и `writable_collision`, поэтому исправление адреса снимает старую ошибку, а новая коллизия обнаруживается заново.
- TCP и Serial regression tests проверяют старый writable address release, конфликт с соседним proxy, сохранение last-good point value в Fault и восстановление на новом свободном адресе.


### Дополнение: Niagara BModbusTcpSlaveNetwork — Socket Timeout = 0 в Property Sheet (28.12.2026)

- Сверил editor validation с runtime-семантикой `removeOldSessions`: нулевой `socket_timeout_ms` означает отключённое idle-expiry, а не ошибочную конфигурацию.
- `NetworkPropertyDraft::TcpSlave::save` больше не запрещает 0; значение сохраняется без нормализации, а `current_connections` остаётся runtime telemetry и не затирается редактором.
- Проверка `maximum_connections > 0` и `port > 0` сохранена. Ограничение `ZeroSocketTimeout` остаётся для TCP Client profile, где это отдельная настройка сокетного connect/read timeout.
- Добавлен regression test `tcp_slave_editor_preserves_zero_socket_timeout_as_never_expire`.
- Коммит: `1700a14c`. Тест добавлен, но не исполнен: локальный Cargo toolchain недоступен, CI run для нового HEAD ещё не подтверждён.
- Дополнительный lifecycle regression: переход `socket_timeout_ms: 10_000 → 0` через `apply_network_property_change` возвращает все старые connection IDs, сбрасывает счётчик, требует повторного listener start и после старта сохраняет новый peer даже при `now_ms = u64::MAX`. Тест `zero_socket_timeout_property_change_restarts_listener_and_disables_idle_expiry`; коммит `23f1619a`.


### BModbusTcpGateway — fail-closed перенос endpoint changed()/getInetAddr() (28.12.2026)

- Сверено с Niagara bytecode inventory: `BModbusTcpGateway` содержит `getIpAddress/setIpAddress`, `getPort/setPort`, `getInetAddr`, `changed(Property, Context)`, `sendSync` и socket status. Существующий Rust `TcpGatewayRuntime` уже обслуживает один shared TCP session для нескольких Unit ID и перезапускает соединение при смене endpoint.
- Закрыл пропуск в property-change path: добавлен `TcpGatewayEndpointError` и `try_update_endpoint`. До закрытия старого socket/session и изменения live config проверяются адрес и порт; пустой/невалидный hostname и port 0 отклоняются атомарно.
- Поддержаны IPv4, IPv6 и DNS hostname; hostname проверяется по длине DNS label, запрещены пробелы, пустые label и дефисы на краях label. Placeholder Niagara `###.###.###.###` корректно не принимается как готовый endpoint.
- `TcpGatewayStationRuntime::try_update_endpoint` теперь возвращает типизированную ошибку и сбрасывает in-flight poll только после валидного изменения endpoint. Старые bool wrappers сохранены для совместимости и при invalid draft не меняют live endpoint.
- `TcpGatewayEndpointError` экспортирован из crate. Добавлены tests: invalid endpoint не меняет IP/port; IPv4/IPv6/DNS принимаются, malformed hostname отклоняется. Коммиты: `a1a6b758` (runtime + tests), `f7033c91` (crate export).
- Тесты пока только добавлены и проверены чтением исходника; Cargo/rustfmt/Clippy не исполнены. На текущем HEAD CI run отдельно не подтверждён.


### BModbusTcpGateway — отклонение whitespace endpoint draft без обрыва live socket (28.12.2026)

- Повторная проверка `validate_gateway_endpoint` выявила, что прежний `trim()` выполнялся до проверки whitespace, из-за чего ведущие/концевые пробелы фактически нормализовались и принимались.
- Исправлено: проверяется исходная строка; пустая строка отдельно даёт `EmptyAddress`, любой ведущий/концевой/внутренний whitespace даёт `InvalidAddress`. Endpoint не нормализуется молча.
- Добавлены `gateway_endpoint_rejects_leading_trailing_and_embedded_whitespace` и `invalid_whitespace_draft_does_not_close_or_replace_open_gateway_session`; второй проверяет сохранение IP/port и состояния `Opened` после невалидного изменения.
- Коммит `af9c0a9a`. Исходник проверен через GitHub; Cargo tests/rustfmt/Clippy не исполнены, CI для нового HEAD ещё не подтверждён.


### BModbusTcpDevice — fail-closed changed(ipAddress/port) до сброса Station polls (28.12.2026)

- Перенесена дополнительная часть Niagara TCP Device property-change lifecycle: IP/hostname и port проверяются до закрытия TCP session и до отзыва pending transactions.
- `TcpClientConfigChange::RejectedInvalidEndpoint` возвращает исходный draft address/port; некорректное промежуточное значение Property Sheet не меняет endpoint, decoder, pending MBAP transactions и Connected state.
- Station-level `apply_device_config_change` выполняет ту же проверку до `clear_pending()`, поэтому невалидный draft не отзывает poll leases и in-flight point operations.
- Допускаются IPv4, IPv6 и DNS hostname; запрещены пустой адрес, пробелы, некорректные DNS labels и port 0.
- Добавлены `invalid_endpoint_draft_preserves_open_socket_and_pending_transaction` и `tcp_client_endpoint_validation_accepts_ip_and_dns_but_rejects_bad_drafts`.
- Коммит `a710bf1c`. Проверка — чтение исходника после commit; Cargo test/rustfmt/Clippy пока не исполнены.


### BModbusSerialSlaveNetwork — перенос RX timing и receiver priority (28.12.2026)

- Закрыт пропуск между Niagara serial network properties и `SerialServerStream`: `SerialSlaveNetworkConfig` теперь хранит `max_rx_inter_character_delay_ms` и `rx_priority`, с начальными значениями 50 ms и false.
- `SerialServerStationRuntime::new()` и `apply_network_config()` передают фактические значения в RX stream; больше нет захардкоженных `50` и `false`.
- Изменение inter-character timeout пересоздаёт только receiver state и явно отбрасывает частичный кадр; изменение одного `rx_priority` применяется без потери частичного кадра.
- Добавлен regression test `niagara_serial_server_rx_timing_and_priority_properties_are_applied`: проверяет оба перехода, частичный кадр и Niagara priority levels 5/7.
- `SerialServerStream::set_rx_priority()` обновляет scheduling-only property без изменения framing.
- Коммиты: `1a3c7d91` (profile/defaults), `c02dd5a0` (stream property), `97f56828` (Station wiring + test).
- Тест добавлен и сверён по исходнику; Cargo test, rustfmt и Clippy ещё не исполнены в этой среде.


### BModbusSerialSlaveNetwork — Niagara Property Sheet → Station runtime без потери настроек (28.12.2026)

- Закрыт пропуск, обнаруженный после первичного переноса RX timing: `NetworkPropertyDraft::SerialSlave` ранее не содержал `max_rx_inter_character_delay_ms` и `rx_priority`, поэтому редактирование/сохранение Property Sheet теряло эти значения и не могло управлять RX runtime.
- Поля добавлены в draft; `load()` переносит их из live config, `save()` сохраняет обратно без подмены значений.
- Добавлен round-trip test `serial_slave_editor_roundtrip_persists_rx_timing_and_priority`, проверяющий inter-message delay, inter-character timeout, priority и сохранение остальных сетевых параметров.
- Коммит: `5865283a`. Тест добавлен, но Cargo test/rustfmt/Clippy не исполнены.


### BModbusSerialSlaveNetwork — обнаружение изменения физических UART properties (28.12.2026)

- Проверка после сквозного переноса выявила ещё один разрыв: `apply_network_config()` принимал новый `serial_port_config`, но возвращал `Unchanged`, не сообщая Host, что физический COM/TTY handle необходимо закрыть и открыть с новыми параметрами.
- Добавлен `SerialServerNetworkChange::PortReopenRequired` с предыдущей и запрошенной конфигурациями порта, признаком сброса receiver и числом отброшенных частичных байтов.
- Изменение только UART properties теперь явно требует Host reopen; изменение framing одновременно отражается в `receiver_reset`. Остальные изменения сохраняют прежние результаты `Unchanged` / `ReceiverReset`.
- Добавлен regression test `niagara_serial_server_port_property_change_requests_host_reopen`, который проверяет требование reopen и то, что изменение UART properties само по себе не теряет частичный кадр.
- Коммит: `d2c61157`. Тест добавлен и проверен чтением исходника; Cargo tests, Clippy и rustfmt не запускались.


### BModbusSerialSlaveNetwork — Host применяет PortReopenRequired заменой физического handle (28.12.2026)

- Продолжен сквозной путь после результата `SerialServerNetworkChange::PortReopenRequired`: `SerialHostAdapter::replace_port(new_handle)` устанавливает заново открытый COM/TTY handle.
- При замене атомарно очищается очередь TX старого порта и возвращается количество отброшенных байтов. Это не позволяет кадрам, поставленным в очередь для старой физической линии, уйти на новый порт.
- Открытие/настройка системного COM/TTY остаётся обязанностью платформенного Host; адаптер не выдумывает параметры UART и не открывает второй протокол на той же линии.
- Добавлен тест `replacing_uart_handle_discards_old_port_transmit_queue`: очередь старого порта удаляется, новый handle не получает старые байты.
- Коммит: `7dfea05a`. Тест добавлен и исходник повторно прочитан; Cargo/Clippy/rustfmt/CI не запускались.


### BModbusSerialSlaveNetwork — сквозное применение UART properties через Host (28.12.2026)

- Закрыт следующий разрыв между Station и физическим COM/TTY: `SerialHostAdapter::apply_server_network_config()` сравнивает текущие и новые `SerialPortConfig`, открывает новый handle через платформенный Host callback ДО фиксации новых настроек Station, затем применяет конфигурацию и заменяет handle через `replace_port()`.
- Если открыть новый порт не удалось, метод возвращает Host IO error; прежняя Station-конфигурация, физический handle и очередь TX остаются без изменений. Это fail-closed поведение.
- При успешной замене очищается очередь старого порта, поэтому ранее поставленные кадры не уходят на другую физическую линию. Изменение настроек не создаёт смешанный протокол на одном RS-485.
- Добавлены тесты `host_reopens_uart_before_committing_niagara_port_properties` и `failed_uart_reopen_keeps_old_station_config_and_transmit_queue`.
- `SerialServerStationRuntime::serial_port_config()` предоставляет Host только текущий снимок физических параметров; открытие COM/TTY остаётся обязанностью платформенного callback.
- Коммиты: `0a679b41`, `d8a533c2`, `dbb646dd`. Исходники повторно проверены после коммитов. Cargo tests, Clippy, rustfmt и физический COM acceptance не запускались.

- Дополнительная compile-review после расширения `PortReopenRequired`: удалён некорректный `Copy` derive у `SerialServerNetworkChange`, поскольку варианты теперь содержат `SerialPortConfig` с `BTreeMap`; `Clone/PartialEq/Eq` сохранены. Host сопоставляет результат по ссылке, сохраняя значение для возврата. Коммит: `9cae1806`.


### BModbusSlaveNetwork / ModbusSlaveRxDriver — Niagara sniffer mode (28.12.2026)

- Проверены реальные классы из `/niagara.zip`: `modbusSlave-rt.jar`, `BModbusSlaveNetwork`, `ModbusSlaveRxDriver`, `ModbusSlaveSerialComm`. В bytecode `messageComplete()` сначала проверяет RTU CRC либо ASCII LRC, увеличивает сетевой счётчик ошибки при плохом кадре, а при `getSnifferMode()==true` не ставит `UnsolicitedMessageElement` в очередь `ModbusUnsolicitedReceive`. Следовательно, sniffer — пассивный приём/контроль кадров без исполнения серверной команды и без ответа.
- В Rust `SerialServerStationRuntime::dispatch_frame()` перенесено это поведение: RTU проверяется `verify_crc`, ASCII — `decode_ascii_frame` (включая LRC); плохие кадры учитываются в network CRC/LRC counters; в обоих случаях запрос не попадает в Unit-ID dispatcher и не создаёт ответ.
- Изменение `sniffer_mode` теперь считается lifecycle/framing change и сбрасывает незавершённый RX кадр, чтобы один кадр не обрабатывался в разных режимах.
- Добавлены тесты `niagara_serial_slave_sniffer_validates_frames_without_dispatching_requests` и `toggling_niagara_sniffer_mode_retires_partial_frame_before_mode_switch`.
- Ограничение: Java `ModbusSlaveRxDriver` также пишет принятые кадры в Niagara Log и считает общее количество received; текущий Rust diagnostics пока имеет CRC/LRC/transaction/partial counters, но не полный аналог message log/received total. Эти поля не заявлены перенесёнными.
- Коммиты: `11340142`, `f148b93f`. Проверка bytecode выполнена непосредственно по сохранённому `niagara.zip`; Cargo/rustfmt/Clippy и CI для новых тестов ещё не запускались.
- Дополнительно добавлен ASCII regression `niagara_serial_slave_ascii_sniffer_validates_lrc_without_dispatching`: корректный ASCII/LRC кадр не запускает серверную команду, повреждённый LRC увеличивает только сетевой LRC counter. Коммит: `57a542bb`.


### BModbusAsyncNetwork.sendSync() — запрет активной передачи в Sniffer Mode (28.12.2026)

- Повторно разобран байткод `modbusAsync-rt.jar`: `BModbusAsyncNetwork.sendSync(message, timeout, retries)` первым действием проверяет `getSnifferMode()` и возвращает `null`, не вызывая `BModbusClientNetwork.sendSync`; значит при `snifferMode=true` ModbusAsync Network является receive-only и не должна выпускать запросы на RS-485.
- В Rust добавлен `SerialClientSessionError::SnifferModeActive`; общий `AsyncSerialClientSession::ensure_transmit_ready()` теперь закрывает передачу до формирования кадра и постановки pending transaction. Так блокируются FC01–FC04, write-функции, FC07, FC20/FC21 и все Station entry points, использующие общий session lane: PollGroup, proxy polling, ping, Discover, Preset Batch, String Record и File Manager.
- Existing `SerialRx` сохраняет Niagara-правило RTU Sniffer: собирать ровно `rtuSnifferModeBufferSize` байт и выдавать capture chunk; для ASCII остаётся штатное ':' → LF framing. Этот перенос не меняет passive capture и не подменяет его серверным dispatcher.
- Добавлены тесты `niagara_sniffer_mode_blocks_all_active_serial_request_lanes` (FC03, FC06, FC20) и `disabling_niagara_sniffer_mode_restores_normal_serial_request_admission`.
- Небольшое намеренное отличие от Niagara: вместо `null` + последующего transport timeout Rust возвращает явную ошибку `SnifferModeActive` до учёта/постановки запроса. Это не создаёт ложные timeout/tx статистики и позволяет UI показать, почему передача запрещена.
- Проверено статически: все низкоуровневые queue методы сводятся к общему admission gate; Station wrappers используют эти queue методы. Cargo/rustfmt/Clippy и CI для новых тестов ещё не запускались.
- Коммиты: `57c19e9d`, `ff39079d`.


### BModbusAsyncNetwork.reopenPort() — Host UART lifecycle для async client (28.12.2026)

- В дополнение к server Host path добавлен `SerialHostAdapter::apply_client_network_config()`: принимает Station `AsyncSerialClientStationRuntime`, его `ClientStringRecordManager`, новую `AsyncSerialNetworkConfig` и платформенный `open_port` callback.
- При смене физического порта новый handle открывается до изменения Station; после `apply_network_config_with_managed_client_string_records()` Host меняет handle и отбрасывает TX очередь старой линии. При ошибке открытия старая конфигурация/handle/очередь сохраняются.
- Обязательный `ClientStringRecordManager` нужен для корректной отмены pending FC20/FC21 operation token при сбросе receiver; Host не оставляет компонент в вечном busy после смены порта.
- Добавлены `host_reopens_async_client_uart_before_committing_niagara_network_properties` и `failed_async_client_uart_reopen_preserves_station_and_old_tx_queue`.
- Это Rust-эквивалент lifecycle `BModbusAsyncNetwork.reopenPort()` / `restartSerialNetwork()` с безопасным порядком Host open → Station reconfigure → handle swap. Реальное открытие и настройка COM/TTY остаются обязанностью переданного платформенного callback.
- Коммит: `691af9d8` (Host API/tests), `127c35e5` (String Record lifecycle fencing). Cargo/rustfmt/Clippy и физический UART acceptance не запускались.
