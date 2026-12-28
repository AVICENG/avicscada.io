# Каталог классов Niagara Modbus — исходный niagara.zip

**Источник:** Tridium Niagara 4.7.110.32, архив `niagara.zip` из Library. Это каталог фактических JAR/CLASS/XML, не догадка по именам модулей.

## Сводка

| JAR | Class-файлов | Baja types |
|---|---:|---:|
| `modbusAsync-rt.jar` | 6 | 3 |
| `modbusAsync-wb.jar` | 2 | 1 |
| `modbusCore-rt.jar` | 95 | 65 |
| `modbusCore-wb.jar` | 19 | 5 |
| `modbusSlave-rt.jar` | 7 | 3 |
| `modbusSlave-wb.jar` | 2 | 1 |
| `modbusTcp-rt.jar` | 11 | 7 |
| `modbusTcp-wb.jar` | 4 | 2 |
| `modbusTcpSlave-rt.jar` | 8 | 3 |
| `modbusTcpSlave-wb.jar` | 2 | 1 |
| `modbusTcpSlaveMigrator-wb.jar` | 1 | 1 |

**Итого:** 11 JAR, 157 `.class` файлов (включая вложенные/анонимные классы), 92 объявленных Baja types.

## `modbusAsync-rt.jar`

- Class files: 6
- Baja types: 3
- Dependencies: driver-rt, history-rt, schedule-rt, web-rt, net-rt, baja, platform-rt, modbusCore-rt, control-rt, bql-rt, chart-rt, gx-rt, alarm-rt, entityIo-rt, serial-rt, file-rt, basicDriver-rt, query-rt, fox-rt

### Registered types

- `ModbusAsyncDevice` → `com.tridium.modbusAsync.BModbusAsyncDevice`
- `ModbusAsyncDeviceFolder` → `com.tridium.modbusAsync.BModbusAsyncDeviceFolder`
- `ModbusAsyncNetwork` → `com.tridium.modbusAsync.BModbusAsyncNetwork`

### All class files

- `com.tridium.modbusAsync.BModbusAsyncDevice`
- `com.tridium.modbusAsync.BModbusAsyncDeviceFolder`
- `com.tridium.modbusAsync.BModbusAsyncNetwork`
- `com.tridium.modbusAsync.comm.ModbusAsyncRxDriver`
- `com.tridium.modbusAsync.comm.ModbusAsyncSerialComm`
- `com.tridium.modbusAsync.comm.ModbusAsyncTxDriver`

## `modbusAsync-wb.jar`

- Class files: 2
- Baja types: 1
- Dependencies: wiresheet-wb, bajaScript-ux, pxEditor-wb, web-rt, net-rt, template-rt, modbusCore-rt, backup-wb, tagdictionary-rt, control-rt, smartTableHx-wb, chart-rt, neql-rt, driver-wb, workbench-wb, serial-rt, file-rt, schedule-wb, gx-wb, converters-rt, bajaui-wb, bql-rt, bajaux-rt, query-rt, search-rt, modbusCore-wb, schedule-rt, backup-rt, baja, nsh-wb, wbutil-wb, jetty-rt, webEditors-ux, gx-rt, chart-wb, alarm-rt, template-wb, box-rt, fox-rt, driver-rt, history-rt, pdf-wb, platform-rt, queryTable-wb, bajaux-ux, js-ux, hx-wb, modbusAsync-rt, entityIo-rt, basicDriver-rt

### Registered types

- `ModbusAsyncDeviceManager` → `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager`

### All class files

- `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager`
- `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager$ModbusAsyncModel`

## `modbusCore-rt.jar`

- Class files: 95
- Baja types: 65
- Dependencies: driver-rt, history-rt, schedule-rt, web-rt, net-rt, baja, platform-rt, control-rt, bql-rt, chart-rt, gx-rt, alarm-rt, entityIo-rt, file-rt, serial-rt, basicDriver-rt, query-rt, fox-rt

### Registered types

- `ModbusDevice` → `com.tridium.modbusCore.BModbusDevice`
- `ModbusNetwork` → `com.tridium.modbusCore.BModbusNetwork`
- `FlexAddress` → `com.tridium.modbusCore.datatypes.BFlexAddress`
- `ModbusConfig` → `com.tridium.modbusCore.datatypes.BModbusConfig`
- `ModbusFileRecord` → `com.tridium.modbusCore.datatypes.BModbusFileRecord`
- `ModbusStringRecord` → `com.tridium.modbusCore.datatypes.BModbusStringRecord`
- `AddressFormatEnum` → `com.tridium.modbusCore.enums.BAddressFormatEnum`
- `DataByteOrderEnum` → `com.tridium.modbusCore.enums.BDataByteOrderEnum`
- `DataSourceEnum` → `com.tridium.modbusCore.enums.BDataSourceEnum`
- `DataTypeEnum` → `com.tridium.modbusCore.enums.BDataTypeEnum`
- `DeviceDataModeEnum` → `com.tridium.modbusCore.enums.BDeviceDataModeEnum`
- `ModbusDataModeEnum` → `com.tridium.modbusCore.enums.BModbusDataModeEnum`
- `RegisterTypeEnum` → `com.tridium.modbusCore.enums.BRegisterTypeEnum`
- `RegisterTypesEnum` → `com.tridium.modbusCore.enums.BRegisterTypesEnum`
- `StatusTypeEnum` → `com.tridium.modbusCore.enums.BStatusTypeEnum`
- `EnumBitsPoint` → `com.tridium.modbusCore.point.BEnumBitsPoint`
- `EnumBitsWritable` → `com.tridium.modbusCore.point.BEnumBitsWritable`
- `IModbusBooleanProxyExt` → `com.tridium.modbusCore.point.BIModbusBooleanProxyExt`
- `IModbusEnumBitsProxyExt` → `com.tridium.modbusCore.point.BIModbusEnumBitsProxyExt`
- `IModbusNumericBitsProxyExt` → `com.tridium.modbusCore.point.BIModbusNumericBitsProxyExt`
- `IModbusNumericProxyExt` → `com.tridium.modbusCore.point.BIModbusNumericProxyExt`
- `IModbusReadProxyExt` → `com.tridium.modbusCore.point.BIModbusReadProxyExt`
- `IModbusRegisterBitProxyExt` → `com.tridium.modbusCore.point.BIModbusRegisterBitProxyExt`
- `IModbusStringProxyExt` → `com.tridium.modbusCore.point.BIModbusStringProxyExt`
- `ModbusProxyExt` → `com.tridium.modbusCore.point.BModbusProxyExt`
- `NumericBitsPoint` → `com.tridium.modbusCore.point.BNumericBitsPoint`
- `NumericBitsWritable` → `com.tridium.modbusCore.point.BNumericBitsWritable`
- `RegisterBitPoint` → `com.tridium.modbusCore.point.BRegisterBitPoint`
- `RegisterBitWritable` → `com.tridium.modbusCore.point.BRegisterBitWritable`
- `ModbusClientDevice` → `com.tridium.modbusCore.client.BModbusClientDevice`
- `ModbusClientNetwork` → `com.tridium.modbusCore.client.BModbusClientNetwork`
- `CommStatus` → `com.tridium.modbusCore.client.datatypes.BCommStatus`
- `DevicePollConfigEntry` → `com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry`
- `DevicePollConfigTable` → `com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable`
- `ModbusClientExceptionStatus` → `com.tridium.modbusCore.client.datatypes.BModbusClientExceptionStatus`
- `ModbusClientPresetComponent` → `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent`
- `ModbusClientPresetRegisters` → `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters`
- `ModbusClientPresetRegister` → `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister`
- `ModbusClientPresetCoils` → `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoils`
- `ModbusClientPresetCoil` → `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil`
- `ModbusClientConfig` → `com.tridium.modbusCore.client.datatypes.BModbusClientConfig`
- `ModbusClientStringRecord` → `com.tridium.modbusCore.client.datatypes.BModbusClientStringRecord`
- `CommStatusEnum` → `com.tridium.modbusCore.client.enums.BCommStatusEnum`
- `ReplaceExistingEnum` → `com.tridium.modbusCore.client.enums.BReplaceExistingEnum`
- `ModbusClientProxyExt` → `com.tridium.modbusCore.client.point.BModbusClientProxyExt`
- `ModbusClientBooleanProxyExt` → `com.tridium.modbusCore.client.point.BModbusClientBooleanProxyExt`
- `ModbusClientEnumBitsProxyExt` → `com.tridium.modbusCore.client.point.BModbusClientEnumBitsProxyExt`
- `ModbusClientNumericBitsProxyExt` → `com.tridium.modbusCore.client.point.BModbusClientNumericBitsProxyExt`
- `ModbusClientNumericProxyExt` → `com.tridium.modbusCore.client.point.BModbusClientNumericProxyExt`
- `ModbusClientRegisterBitProxyExt` → `com.tridium.modbusCore.client.point.BModbusClientRegisterBitProxyExt`
- `ModbusClientStringProxyExt` → `com.tridium.modbusCore.client.point.BModbusClientStringProxyExt`
- `ModbusClientPointDeviceExt` → `com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt`
- `ModbusClientPointFolder` → `com.tridium.modbusCore.client.point.BModbusClientPointFolder`
- `ModbusClientPollGroup` → `com.tridium.modbusCore.client.point.BModbusClientPollGroup`
- `ModbusServerDevice` → `com.tridium.modbusCore.server.BModbusServerDevice`
- `ModbusServerNetwork` → `com.tridium.modbusCore.server.BModbusServerNetwork`
- `ModbusRegisterRangeEntry` → `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry`
- `ModbusRegisterRangeTable` → `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable`
- `ModbusServerStringRecord` → `com.tridium.modbusCore.server.datatypes.BModbusServerStringRecord`
- `ModbusServerProxyExt` → `com.tridium.modbusCore.server.point.BModbusServerProxyExt`
- `ModbusServerBooleanProxyExt` → `com.tridium.modbusCore.server.point.BModbusServerBooleanProxyExt`
- `ModbusServerNumericProxyExt` → `com.tridium.modbusCore.server.point.BModbusServerNumericProxyExt`
- `ModbusServerRegisterBitProxyExt` → `com.tridium.modbusCore.server.point.BModbusServerRegisterBitProxyExt`
- `ModbusServerPointDeviceExt` → `com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt`
- `ModbusServerPointFolder` → `com.tridium.modbusCore.server.point.BModbusServerPointFolder`

### All class files

- `com.tridium.modbusCore.BModbusDevice`
- `com.tridium.modbusCore.BModbusNetwork`
- `com.tridium.modbusCore.BModbusNetwork$NameSubscriber`
- `com.tridium.modbusCore.ModbusErrorCodes`
- `com.tridium.modbusCore.ModbusException`
- `com.tridium.modbusCore.client.BModbusClientDevice`
- `com.tridium.modbusCore.client.BModbusClientNetwork`
- `com.tridium.modbusCore.client.datatypes.BCommStatus`
- `com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry`
- `com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable`
- `com.tridium.modbusCore.client.datatypes.BModbusClientConfig`
- `com.tridium.modbusCore.client.datatypes.BModbusClientExceptionStatus`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoils`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$BaseAddressSubscriber`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$ModbusClientWriteRequest`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters`
- `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters$ModbusWriteFloatRequest`
- `com.tridium.modbusCore.client.datatypes.BModbusClientStringRecord`
- `com.tridium.modbusCore.client.enums.BCommStatusEnum`
- `com.tridium.modbusCore.client.enums.BReplaceExistingEnum`
- `com.tridium.modbusCore.client.point.BModbusClientBooleanProxyExt`
- `com.tridium.modbusCore.client.point.BModbusClientEnumBitsProxyExt`
- `com.tridium.modbusCore.client.point.BModbusClientNumericBitsProxyExt`
- `com.tridium.modbusCore.client.point.BModbusClientNumericProxyExt`
- `com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt`
- `com.tridium.modbusCore.client.point.BModbusClientPointFolder`
- `com.tridium.modbusCore.client.point.BModbusClientPollGroup`
- `com.tridium.modbusCore.client.point.BModbusClientProxyExt`
- `com.tridium.modbusCore.client.point.BModbusClientRegisterBitProxyExt`
- `com.tridium.modbusCore.client.point.BModbusClientStringProxyExt`
- `com.tridium.modbusCore.datatypes.BFlexAddress`
- `com.tridium.modbusCore.datatypes.BModbusConfig`
- `com.tridium.modbusCore.datatypes.BModbusFileRecord`
- `com.tridium.modbusCore.datatypes.BModbusStringRecord`
- `com.tridium.modbusCore.enums.BAddressFormatEnum`
- `com.tridium.modbusCore.enums.BDataByteOrderEnum`
- `com.tridium.modbusCore.enums.BDataSourceEnum`
- `com.tridium.modbusCore.enums.BDataTypeEnum`
- `com.tridium.modbusCore.enums.BDeviceDataModeEnum`
- `com.tridium.modbusCore.enums.BModbusDataModeEnum`
- `com.tridium.modbusCore.enums.BRegisterTypeEnum`
- `com.tridium.modbusCore.enums.BRegisterTypesEnum`
- `com.tridium.modbusCore.enums.BStatusTypeEnum`
- `com.tridium.modbusCore.messages.ModbusFC23Request`
- `com.tridium.modbusCore.messages.ModbusInputStream`
- `com.tridium.modbusCore.messages.ModbusMessage`
- `com.tridium.modbusCore.messages.ModbusMessageConst`
- `com.tridium.modbusCore.messages.ModbusOutputStream`
- `com.tridium.modbusCore.messages.ModbusReadExceptionStatusRequest`
- `com.tridium.modbusCore.messages.ModbusReadExceptionStatusResponse`
- `com.tridium.modbusCore.messages.ModbusReadFileRequest`
- `com.tridium.modbusCore.messages.ModbusReadRequest`
- `com.tridium.modbusCore.messages.ModbusReceivedMessage`
- `com.tridium.modbusCore.messages.ModbusResponse`
- `com.tridium.modbusCore.messages.ModbusWriteFileRequest`
- `com.tridium.modbusCore.messages.ModbusWriteRequest`
- `com.tridium.modbusCore.point.BEnumBitsPoint`
- `com.tridium.modbusCore.point.BEnumBitsWritable`
- `com.tridium.modbusCore.point.BIModbusBooleanProxyExt`
- `com.tridium.modbusCore.point.BIModbusEnumBitsProxyExt`
- `com.tridium.modbusCore.point.BIModbusNumericBitsProxyExt`
- `com.tridium.modbusCore.point.BIModbusNumericProxyExt`
- `com.tridium.modbusCore.point.BIModbusReadProxyExt`
- `com.tridium.modbusCore.point.BIModbusRegisterBitProxyExt`
- `com.tridium.modbusCore.point.BIModbusStringProxyExt`
- `com.tridium.modbusCore.point.BModbusProxyExt`
- `com.tridium.modbusCore.point.BModbusProxyExt$1`
- `com.tridium.modbusCore.point.BNumericBitsPoint`
- `com.tridium.modbusCore.point.BNumericBitsWritable`
- `com.tridium.modbusCore.point.BRegisterBitPoint`
- `com.tridium.modbusCore.point.BRegisterBitWritable`
- `com.tridium.modbusCore.server.BModbusServerDevice`
- `com.tridium.modbusCore.server.BModbusServerNetwork`
- `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry`
- `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable`
- `com.tridium.modbusCore.server.datatypes.BModbusServerStringRecord`
- `com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest`
- `com.tridium.modbusCore.server.messages.ModbusServerReadFileResponse`
- `com.tridium.modbusCore.server.messages.ModbusServerReadRequest`
- `com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest`
- `com.tridium.modbusCore.server.messages.ModbusServerWriteFileResponse`
- `com.tridium.modbusCore.server.messages.ModbusServerWriteReadRequest`
- `com.tridium.modbusCore.server.messages.ModbusServerWriteRequest`
- `com.tridium.modbusCore.server.point.BModbusServerBooleanProxyExt`
- `com.tridium.modbusCore.server.point.BModbusServerNumericProxyExt`
- `com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt`
- `com.tridium.modbusCore.server.point.BModbusServerPointFolder`
- `com.tridium.modbusCore.server.point.BModbusServerProxyExt`
- `com.tridium.modbusCore.server.point.BModbusServerRegisterBitProxyExt`
- `com.tridium.modbusCore.server.util.TLinkedListElement`
- `com.tridium.modbusCore.server.util.TLinkedListManager`
- `com.tridium.modbusCore.server.util.TLinkedListManager$Enumerator`

## `modbusCore-wb.jar`

- Class files: 19
- Baja types: 5
- Dependencies: wiresheet-wb, bajaScript-ux, schedule-rt, pxEditor-wb, web-rt, net-rt, template-rt, backup-rt, baja, modbusCore-rt, nsh-wb, tagdictionary-rt, backup-wb, control-rt, smartTableHx-wb, wbutil-wb, chart-rt, jetty-rt, neql-rt, webEditors-ux, gx-rt, chart-wb, alarm-rt, driver-wb, workbench-wb, serial-rt, file-rt, template-wb, box-rt, schedule-wb, gx-wb, fox-rt, driver-rt, history-rt, pdf-wb, platform-rt, converters-rt, bajaui-wb, queryTable-wb, bajaux-ux, bql-rt, js-ux, bajaux-rt, hx-wb, entityIo-rt, basicDriver-rt, query-rt, search-rt

### Registered types

- `FlexAddressFE` → `com.tridium.modbusCore.ui.BFlexAddressFE`
- `ModbusDeviceManager` → `com.tridium.modbusCore.ui.BModbusDeviceManager`
- `ModbusPointManager` → `com.tridium.modbusCore.ui.BModbusPointManager`
- `ModbusClientPointManager` → `com.tridium.modbusCore.client.ui.BModbusClientPointManager`
- `ModbusServerPointManager` → `com.tridium.modbusCore.server.ui.BModbusServerPointManager`

### All class files

- `com.tridium.modbusCore.client.ui.BModbusClientPointManager`
- `com.tridium.modbusCore.server.ui.BModbusServerPointManager`
- `com.tridium.modbusCore.ui.BFlexAddressFE`
- `com.tridium.modbusCore.ui.BModbusDeviceManager`
- `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusController`
- `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusModel`
- `com.tridium.modbusCore.ui.BModbusPointManager`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusAbsAddress`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBeginningBit`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBitNumber`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataSource`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataType`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumRegisters`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumberOfBits`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointController`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointModel`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusRegType`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusStatusType`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusType`

## `modbusSlave-rt.jar`

- Class files: 7
- Baja types: 3
- Dependencies: driver-rt, history-rt, schedule-rt, web-rt, net-rt, baja, platform-rt, modbusCore-rt, control-rt, bql-rt, chart-rt, gx-rt, alarm-rt, entityIo-rt, serial-rt, file-rt, basicDriver-rt, query-rt, fox-rt

### Registered types

- `ModbusSlaveDevice` → `com.tridium.modbusSlave.BModbusSlaveDevice`
- `ModbusSlaveDeviceFolder` → `com.tridium.modbusSlave.BModbusSlaveDeviceFolder`
- `ModbusSlaveNetwork` → `com.tridium.modbusSlave.BModbusSlaveNetwork`

### All class files

- `com.tridium.modbusSlave.BModbusSlaveDevice`
- `com.tridium.modbusSlave.BModbusSlaveDeviceFolder`
- `com.tridium.modbusSlave.BModbusSlaveNetwork`
- `com.tridium.modbusSlave.comm.ModbusSlaveRxDriver`
- `com.tridium.modbusSlave.comm.ModbusSlaveSerialComm`
- `com.tridium.modbusSlave.comm.ModbusUnsolicitedReceive`
- `com.tridium.modbusSlave.comm.UnsolicitedMessageElement`

## `modbusSlave-wb.jar`

- Class files: 2
- Baja types: 1
- Dependencies: modbusSlave-rt, wiresheet-wb, bajaScript-ux, pxEditor-wb, web-rt, net-rt, template-rt, modbusCore-rt, backup-wb, tagdictionary-rt, control-rt, smartTableHx-wb, chart-rt, neql-rt, driver-wb, workbench-wb, serial-rt, file-rt, schedule-wb, gx-wb, converters-rt, bajaui-wb, bql-rt, bajaux-rt, query-rt, search-rt, modbusCore-wb, schedule-rt, backup-rt, baja, nsh-wb, wbutil-wb, jetty-rt, webEditors-ux, gx-rt, chart-wb, alarm-rt, template-wb, box-rt, fox-rt, driver-rt, history-rt, pdf-wb, platform-rt, queryTable-wb, bajaux-ux, js-ux, hx-wb, entityIo-rt, basicDriver-rt

### Registered types

- `ModbusSlaveDeviceManager` → `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager`

### All class files

- `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager`
- `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager$ModbusSlaveModel`

## `modbusTcp-rt.jar`

- Class files: 11
- Baja types: 7
- Dependencies: driver-rt, history-rt, schedule-rt, web-rt, net-rt, baja, platform-rt, modbusCore-rt, control-rt, bql-rt, chart-rt, gx-rt, alarm-rt, entityIo-rt, serial-rt, file-rt, basicDriver-rt, query-rt, fox-rt

### Registered types

- `ModbusTcpDevice` → `com.tridium.modbusTcp.BModbusTcpDevice`
- `ModbusTcpDeviceFolder` → `com.tridium.modbusTcp.BModbusTcpDeviceFolder`
- `ModbusTcpNetwork` → `com.tridium.modbusTcp.BModbusTcpNetwork`
- `ModbusTcpGatewayDevice` → `com.tridium.modbusTcp.BModbusTcpGatewayDevice`
- `ModbusTcpGatewayDeviceFolder` → `com.tridium.modbusTcp.BModbusTcpGatewayDeviceFolder`
- `ModbusTcpGateway` → `com.tridium.modbusTcp.BModbusTcpGateway`
- `SocketStatusEnum` → `com.tridium.modbusTcp.BSocketStatusEnum`

### All class files

- `com.tridium.modbusTcp.BModbusTcpDevice`
- `com.tridium.modbusTcp.BModbusTcpDeviceFolder`
- `com.tridium.modbusTcp.BModbusTcpGateway`
- `com.tridium.modbusTcp.BModbusTcpGatewayDevice`
- `com.tridium.modbusTcp.BModbusTcpGatewayDeviceFolder`
- `com.tridium.modbusTcp.BModbusTcpNetwork`
- `com.tridium.modbusTcp.BSocketStatusEnum`
- `com.tridium.modbusTcp.comm.ModbusTcpComm`
- `com.tridium.modbusTcp.comm.ModbusTcpRxDriver`
- `com.tridium.modbusTcp.comm.ModbusTcpSendRequest`
- `com.tridium.modbusTcp.comm.ModbusTcpTxDriver`

## `modbusTcp-wb.jar`

- Class files: 4
- Baja types: 2
- Dependencies: wiresheet-wb, bajaScript-ux, pxEditor-wb, web-rt, net-rt, template-rt, modbusCore-rt, backup-wb, tagdictionary-rt, control-rt, smartTableHx-wb, chart-rt, neql-rt, driver-wb, workbench-wb, file-rt, serial-rt, schedule-wb, gx-wb, modbusTcp-rt, converters-rt, bajaui-wb, bql-rt, bajaux-rt, query-rt, search-rt, modbusCore-wb, schedule-rt, backup-rt, baja, nsh-wb, wbutil-wb, jetty-rt, webEditors-ux, gx-rt, chart-wb, alarm-rt, template-wb, box-rt, fox-rt, driver-rt, history-rt, pdf-wb, platform-rt, queryTable-wb, bajaux-ux, js-ux, hx-wb, entityIo-rt, basicDriver-rt

### Registered types

- `ModbusTcpDeviceManager` → `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager`
- `ModbusTcpGatewayDeviceManager` → `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager`

### All class files

- `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager`
- `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager$ModbusTcpModel`
- `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager`
- `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager$ModbusTcpGatewayModel`

## `modbusTcpSlave-rt.jar`

- Class files: 8
- Baja types: 3
- Dependencies: driver-rt, history-rt, schedule-rt, web-rt, net-rt, baja, platform-rt, modbusCore-rt, control-rt, bql-rt, chart-rt, gx-rt, alarm-rt, entityIo-rt, serial-rt, file-rt, basicDriver-rt, query-rt, fox-rt

### Registered types

- `ModbusTcpSlaveDevice` → `com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice`
- `ModbusTcpSlaveDeviceFolder` → `com.tridium.modbusTcpSlave.BModbusTcpSlaveDeviceFolder`
- `ModbusTcpSlaveNetwork` → `com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork`

### All class files

- `com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice`
- `com.tridium.modbusTcpSlave.BModbusTcpSlaveDeviceFolder`
- `com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork`
- `com.tridium.modbusTcpSlave.comm.ModbusTcpServer`
- `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession`
- `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession$ReceiveDriver`
- `com.tridium.modbusTcpSlave.comm.ModbusUnsolicitedReceive`
- `com.tridium.modbusTcpSlave.comm.UnsolicitedMessageElement`

## `modbusTcpSlave-wb.jar`

- Class files: 2
- Baja types: 1
- Dependencies: wiresheet-wb, bajaScript-ux, pxEditor-wb, web-rt, net-rt, template-rt, modbusCore-rt, backup-wb, tagdictionary-rt, control-rt, smartTableHx-wb, chart-rt, neql-rt, driver-wb, workbench-wb, file-rt, serial-rt, schedule-wb, gx-wb, modbusTcpSlave-rt, converters-rt, bajaui-wb, bql-rt, bajaux-rt, query-rt, search-rt, modbusCore-wb, schedule-rt, backup-rt, baja, nsh-wb, wbutil-wb, jetty-rt, webEditors-ux, gx-rt, chart-wb, alarm-rt, template-wb, box-rt, fox-rt, driver-rt, history-rt, pdf-wb, platform-rt, queryTable-wb, bajaux-ux, js-ux, hx-wb, entityIo-rt, basicDriver-rt

### Registered types

- `ModbusTcpSlaveDeviceManager` → `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager`

### All class files

- `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager`
- `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager$ModbusTcpSlaveModel`

## `modbusTcpSlaveMigrator-wb.jar`

- Class files: 1
- Baja types: 1
- Dependencies: wiresheet-wb, bajaScript-ux, pxEditor-wb, web-rt, net-rt, template-rt, modbusCore-rt, tagdictionary-rt, backup-wb, control-rt, smartTableHx-wb, chart-rt, neql-rt, driver-wb, workbench-wb, serial-rt, file-rt, schedule-wb, gx-wb, modbusTcpSlave-rt, converters-rt, bajaui-wb, bql-rt, bajaux-rt, query-rt, search-rt, modbusCore-wb, schedule-rt, migration-rt, backup-rt, baja, nsh-wb, wbutil-wb, jetty-rt, webEditors-ux, gx-rt, chart-wb, alarm-rt, template-wb, box-rt, fox-rt, driver-rt, modbusTcpSlave-wb, history-rt, pdf-wb, platform-rt, queryTable-wb, bajaux-ux, js-ux, hx-wb, entityIo-rt, basicDriver-rt

### Registered types

- `ModbusTcpSlaveConverter` → `com.tridium.modbusTcpSlaveMigrator.BModbusTcpSlaveConverter`

### All class files

- `com.tridium.modbusTcpSlaveMigrator.BModbusTcpSlaveConverter`