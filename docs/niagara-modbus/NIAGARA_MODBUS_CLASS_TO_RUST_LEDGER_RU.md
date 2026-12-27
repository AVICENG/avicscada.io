# Полный class → Rust ledger Niagara Modbus

Источник: все class-файлы из 11 Modbus JAR в niagara.zip (Niagara 4.7.110.32).
Всего class entries в каталоге: 157. Вложенные/анонимные классы включены.

Это карта назначения каждого скомпилированного Java-класса. Классификация по package/class role — не утверждение, что методовая реализация уже закончена. Каждая строка остаётся незавершённой до проверки полей, методов, defaults, bytecode branches, persistence и Rust tests.

| Niagara class | Target Rust/AVIC component | Completion |
|---|---|---|
| `com.tridium.modbusAsync.BModbusAsyncDevice` | async_serial.rs / Async Serial profile | Not yet method-complete |
| `com.tridium.modbusAsync.BModbusAsyncDeviceFolder` | async_serial.rs / Async Serial profile | Not yet method-complete |
| `com.tridium.modbusAsync.BModbusAsyncNetwork` | async_serial.rs / Async Serial profile | Not yet method-complete |
| `com.tridium.modbusAsync.comm.ModbusAsyncRxDriver` | async_serial.rs / Async Serial profile | Not yet method-complete |
| `com.tridium.modbusAsync.comm.ModbusAsyncSerialComm` | async_serial.rs / Async Serial profile | Not yet method-complete |
| `com.tridium.modbusAsync.comm.ModbusAsyncTxDriver` | async_serial.rs / Async Serial profile | Not yet method-complete |
| `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager$ModbusAsyncModel` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.BModbusDevice` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.BModbusNetwork` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.BModbusNetwork$NameSubscriber` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.ModbusErrorCodes` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.ModbusException` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.client.BModbusClientDevice` | config.rs + client_runtime.rs | Not yet method-complete |
| `com.tridium.modbusCore.client.BModbusClientNetwork` | config.rs + client_runtime.rs | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BCommStatus` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientConfig` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientExceptionStatus` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoils` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$BaseAddressSubscriber` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$ModbusClientWriteRequest` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters$ModbusWriteFloatRequest` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.datatypes.BModbusClientStringRecord` | config.rs / Poll Config | Not yet method-complete |
| `com.tridium.modbusCore.client.enums.BCommStatusEnum` | config.rs + client_runtime.rs | Not yet method-complete |
| `com.tridium.modbusCore.client.enums.BReplaceExistingEnum` | config.rs + client_runtime.rs | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientBooleanProxyExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientEnumBitsProxyExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientNumericBitsProxyExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientNumericProxyExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientPointFolder` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientPollGroup` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientProxyExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientRegisterBitProxyExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.point.BModbusClientStringProxyExt` | client_proxy.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.datatypes.BFlexAddress` | address.rs / FlexAddress | Not yet method-complete |
| `com.tridium.modbusCore.datatypes.BModbusConfig` | config.rs / shared data contracts | Not yet method-complete |
| `com.tridium.modbusCore.datatypes.BModbusFileRecord` | config.rs / shared data contracts | Not yet method-complete |
| `com.tridium.modbusCore.datatypes.BModbusStringRecord` | config.rs / shared data contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BAddressFormatEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BDataByteOrderEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BDataSourceEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BDataTypeEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BDeviceDataModeEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BModbusDataModeEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BRegisterTypeEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BRegisterTypesEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.enums.BStatusTypeEnum` | enums.rs / enum contracts | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusFC23Request` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusInputStream` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusMessage` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusMessageConst` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusOutputStream` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusReadExceptionStatusRequest` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusReadExceptionStatusResponse` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusReadFileRequest` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusReadRequest` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusReceivedMessage` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusResponse` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusWriteFileRequest` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.messages.ModbusWriteRequest` | protocol.rs / message codecs | Not yet method-complete |
| `com.tridium.modbusCore.point.BEnumBitsPoint` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BEnumBitsWritable` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BIModbusBooleanProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BIModbusEnumBitsProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BIModbusNumericBitsProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BIModbusNumericProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BIModbusReadProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BIModbusRegisterBitProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BIModbusStringProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BModbusProxyExt` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BModbusProxyExt$1` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BNumericBitsPoint` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BNumericBitsWritable` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BRegisterBitPoint` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.point.BRegisterBitWritable` | core.rs / shared runtime service | Not yet method-complete |
| `com.tridium.modbusCore.server.BModbusServerDevice` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.BModbusServerNetwork` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry` | server.rs / register ranges and persistence | Not yet method-complete |
| `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable` | server.rs / register ranges and persistence | Not yet method-complete |
| `com.tridium.modbusCore.server.datatypes.BModbusServerStringRecord` | server.rs / register ranges and persistence | Not yet method-complete |
| `com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.messages.ModbusServerReadFileResponse` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.messages.ModbusServerReadRequest` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteFileResponse` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteReadRequest` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.messages.ModbusServerWriteRequest` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.point.BModbusServerBooleanProxyExt` | server_points.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.point.BModbusServerNumericProxyExt` | server_points.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt` | server_points.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.point.BModbusServerPointFolder` | server_points.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.point.BModbusServerProxyExt` | server_points.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.point.BModbusServerRegisterBitProxyExt` | server_points.rs / Station Point Runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.util.TLinkedListElement` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.util.TLinkedListManager` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.server.util.TLinkedListManager$Enumerator` | server.rs / server runtime | Not yet method-complete |
| `com.tridium.modbusCore.client.ui.BModbusClientPointManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.server.ui.BModbusServerPointManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BFlexAddressFE` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusDeviceManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusController` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusModel` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusAbsAddress` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBeginningBit` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBitNumber` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataSource` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataType` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumRegisters` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumberOfBits` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointController` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointModel` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusRegType` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusStatusType` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusCore.ui.BModbusPointManager$ModbusType` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusSlave.BModbusSlaveDevice` | serial_slave.rs / Serial Slave profile | Not yet method-complete |
| `com.tridium.modbusSlave.BModbusSlaveDeviceFolder` | serial_slave.rs / Serial Slave profile | Not yet method-complete |
| `com.tridium.modbusSlave.BModbusSlaveNetwork` | serial_slave.rs / Serial Slave profile | Not yet method-complete |
| `com.tridium.modbusSlave.comm.ModbusSlaveRxDriver` | serial_slave.rs / Serial Slave profile | Not yet method-complete |
| `com.tridium.modbusSlave.comm.ModbusSlaveSerialComm` | serial_slave.rs / Serial Slave profile | Not yet method-complete |
| `com.tridium.modbusSlave.comm.ModbusUnsolicitedReceive` | serial_slave.rs / Serial Slave profile | Not yet method-complete |
| `com.tridium.modbusSlave.comm.UnsolicitedMessageElement` | serial_slave.rs / Serial Slave profile | Not yet method-complete |
| `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager$ModbusSlaveModel` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusTcp.BModbusTcpDevice` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.BModbusTcpDeviceFolder` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.BModbusTcpGateway` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.BModbusTcpGatewayDevice` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.BModbusTcpGatewayDeviceFolder` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.BModbusTcpNetwork` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.BSocketStatusEnum` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.comm.ModbusTcpComm` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.comm.ModbusTcpRxDriver` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.comm.ModbusTcpSendRequest` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.comm.ModbusTcpTxDriver` | tcp.rs / TCP client or gateway profile | Not yet method-complete |
| `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager$ModbusTcpModel` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager$ModbusTcpGatewayModel` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.BModbusTcpSlaveDeviceFolder` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.comm.ModbusTcpServer` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession$ReceiveDriver` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.comm.ModbusUnsolicitedReceive` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.comm.UnsolicitedMessageElement` | tcp_server.rs / TCP Slave Station profile | Not yet method-complete |
| `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager$ModbusTcpSlaveModel` | HTML5 Device/Point/Network Manager | Not yet method-complete |
| `com.tridium.modbusTcpSlaveMigrator.BModbusTcpSlaveConverter` | Rust migration utility (migration-only) | Not yet method-complete |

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
- Уточнение: FC20/FC21 обработаны на уровне server dispatcher и `ServerDeviceMemory`; FC21 обновляет File Record store и возвращает echo request data. Для полного Niagara parity ещё требуется сверить точные ограничения/ошибки malformed multi-subrequest и persistence lifecycle на bytecode.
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

Ниже зафиксированы новые участки, перенесённые в той же ветке Modbus. Источник семантики — классы из `modbusCore-rt.jar`, `modbusTcp-rt.jar`, `modbusSlave-rt.jar` и `modbusTcpSlave-rt.jar` архива `niagara.zip`; это поведенческий перенос, не Java runtime.

| Niagara Java class / behavior | Rust target | Commit | Состояние переноса |
|---|---|---|---|
| `BModbusServerBooleanProxyExt` | `server_points.rs`, `station_bridge.rs` | `e6d6deab`, `15accf78` | Boolean — отдельный coil/discrete input; у Boolean нет RegisterBit offset. |
| `BModbusServerRegisterBitProxyExt` | `server_points.rs`, `station_bridge.rs` | `8ec93301` | Чтение/запись одного 16-bit register, bit mask 0..15; при изменении бита сохраняются остальные биты. Поддержаны Holding и Input Register при публикации Station value. |
| `BModbusRegisterRangeEntry`, `BModbusServerDevice.init*Map` | `server.rs` | `fa4d6e40`, `b11f053c`, `551ab520` | Добавлены restore/snapshot persistedData для coils и обоих register maps. Discrete Input при старте остаётся нулевым, как в Niagara. `criticalData` влияет на persistence flags, а не на размер/формат массива. |
| `BModbusTcpSlaveNetwork.findModbusDevice`, `ModbusUnsolicitedReceive` | `server_units.rs`, `server_dispatch.rs`, `tcp_server_runtime.rs` | `4ed16b71`, `fb6d250f`, `a2195216` | Добавлена маршрутизация по MBAP Unit ID в отдельные device memory и Station bindings. Неизвестный или отключённый Unit ID не получает ответ, как в Niagara. |
| `ModbusTcpSlaveSession`, `ModbusTcpServer` | `tcp_server_runtime.rs`, `tcp_server_sessions.rs` | `1fdc7d54`, `440bc18d` | Состояние listener lifecycle, max connections, socket timeout, current connection accounting; session manager синхронизирует счётчик. Реальный bind/accept/read/write выполняет Station host adapter. |
| `ModbusTcpClient` transaction/response path | `transport_runtime.rs`, `tcp_client_sessions.rs`, `protocol.rs` | `7066abc5`, `0ac76aa7`, `5440e23a`, `e36a392c` | Инкрементальный MBAP decoder, per-session pending table, обработка частичных/склеенных ответов, read decode, write echo validation и Niagara transaction-ID override. |
| `ModbusSlaveSerialComm.performInterMessageDelay` | `transport_runtime.rs`, `serial_server_stream.rs` | `caa0776d`, `cd02712d` | Межсообщенческая задержка считается от времени последнего принятого сообщения, не от последней передачи. |
| Serial/TCP slave Unit ID routing | `serial_server_runtime.rs`, `serial_server_stream.rs`, `tcp_server_sessions.rs` | `1d50cfb2`, `2ea9d084`, `440bc18d` | Общий Station-gated dispatcher теперь может выбирать отдельный slave device по Unit ID для RTU/ASCII и TCP. |

**Ограничение этапа:** эти изменения пока не прошли сборку и тесты — по принятому порядку проверки будут после завершения крупного переноса. Реальные системные сокеты и физический serial handle остаются обязанностью Rust Station host adapter; сам Modbus crate владеет framing, сессиями, маршрутизацией и протокольной логикой.


## Продолжение переноса TCP client sessions и файловых функций (2026-12-27)

- `tcp_client_sessions.rs`: при повторном использовании ещё ожидаемого Transaction ID сессия теперь закрывается fail-closed и возвращает `TransactionIdCollision`; ответ не может быть ошибочно сопоставлен с другой командой после переполнения счётчика.
- `server_dispatch.rs`: уточнены нормативные пределы FC23 (Read 1..125, Write 1..121 регистров), FC20 (byte count до 245, длина одного чтения 1..125 регистров, общий ответ до 250 байт) и FC21 (byte count 9..245, запись 1..122 регистров на subrequest). Неверные длины/количества отклоняются до доступа к памяти или Station admission.
- FC21 уже направляет составную запись через `admit_file_record_writes`; если Station File Object Manager не подключён, команда остаётся fail-closed.
- Реальные TCP sockets и COM handles по-прежнему принадлежат Station host; crate предоставляет session/framing/dispatch, но физический I/O и end-to-end связь ещё требуют интеграции.
- Сборка и тесты не запускались: они отложены до окончания крупного переноса.
