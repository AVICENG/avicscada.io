# План точного поведенческого переноса Niagara Modbus в Rust

## Источник и метод

Исходник — пользовательский `niagara.zip`, Niagara 4.7.110.32. В Modbus JAR находятся скомпилированные `.class`, а не исходные `.java`. Поэтому исходное поведение восстанавливается из трёх уровней доказательств:

1. `META-INF/module.xml`: зарегистрированные Baja types, зависимости и разделение RT/WB.
2. Сигнатуры и bytecode `.class` (`javap -p -s -c`): свойства, методы, ветвления, границы, коды ошибок и преобразования.
3. Эквивалентные Rust tests: граничные значения и поведенческие сценарии; при наличии Niagara Workbench/станции — дифференциальная проверка.

Это не механическая замена синтаксиса Java на Rust. Baja-компоненты и Workbench API не имеют прямого Rust-аналога; их поведение переносится в AVIC Station model, Rust services, commands, validation и HTML5 managers. Java/JVM/Baja runtime в AVIC не добавляются.

## Границы модулей из архива

- `modbusCore-rt`: общий адресный контракт, enum/data types, Modbus message codecs, client/server point extensions, polling configuration, register ranges, file/FC23 messages.
- `modbusCore-wb`: Device Manager, Point Manager, Client Point Manager, Server Point Manager и FlexAddress editor.
- `modbusTcp-rt` + `modbusTcp-wb`: TCP client Network/Device/Gateway и их manager UI.
- `modbusSlave-rt` + `modbusSlave-wb`: serial slave network/device, unsolicited receive path и manager UI.
- `modbusAsync-rt` + `modbusAsync-wb`: отдельный asynchronous serial network/device/transport и manager UI; не смешивать с обычным TCP или синхронным RTU.
- `modbusTcpSlave-rt` + `modbusTcpSlave-wb`: отдельный TCP server/slave runtime и manager UI.
- `modbusTcpSlaveMigrator-wb`: отдельная миграция старой модели в TCP Slave; не часть runtime data path.

Полный поимённый список всех зарегистрированных типов и class-файлов находится в `NIAGARA_MODBUS_CLASS_CATALOG_RU.md`.

## Порядок переноса

1. **Core domain**: FlexAddress, enum tables, register/data types, validation and serialization.
2. **Message layer**: Modbus ADU/PDU codecs, exception mapping, transaction correlation, limits, FC01–FC06, FC08, FC15/16, FC22/23, file records, exception status — каждую функцию подтвердить наличием в Niagara class behavior и тестами.
3. **Client runtime**: Network/Device, Unit ID, poll groups, poll config table, coalescing/limits, communication status, proxy extensions, bit/numeric/string/enum points, presets and write/readback.
4. **TCP transport**: session lifecycle, MBAP transaction IDs, partial reads, timeout/retry and gateway model.
5. **Serial transports**: RTU framing/CRC/timing and separate Async transport semantics; one protocol per physical RS-485 bus.
6. **Server runtime**: register image/range table, point bindings, FC routing, concurrent clients, writes/readback and file operations where Niagara exposes them.
7. **Engineering managers/UI**: Niagara Device Manager and Point Manager behavior, Learn/discovery, import, columns, actions, validation and station-tree bindings.
8. **Migration parity**: reproduce migrator's data conversion only if required for AVIC migration; never ship Java migrator.
9. **E2E acceptance**: HTML tree → Rust Station/Point Runtime → Rust Modbus driver → controller/simulator → readback → quality/timestamp → tree; write path with independent readback.

## Architecture constraints

- Modbus implementation is Rust-only; no Modbus C worker and no Java runtime.
- BACnet remains on its own branch and retains its separate C protocol worker. No BACnet changes in this branch.
- Rust Station owns the canonical network/device/point model, scheduler, polling, command admission, persistence, quality and lifecycle.
- TCP, serial RTU, Async serial, TCP Slave and serial Slave are distinct network/transport profiles, not one generic transport with hidden mode switches.
- Physical RS-485 bus has exactly one assigned protocol.
- No branch proliferation: all Modbus work is committed only to `work/modbus-rust-niagara-single-line-2026-12-27`.

## First recovered contract: BFlexAddress

Bytecode for `com.tridium.modbusCore.datatypes.BFlexAddress` establishes:

- formats are `hex`, `decimal`, `modbus`; default enum is `hex`.
- `isValid()` parses a signed Java integer; Modbus format returns true for values `0 <= n < 50000`. Hex/Decimal return true for non-negative parseable values.
- `setAddressFromString()` is stricter than `isValid()`: Modbus input accepts only `1..9999`, `10001..19999`, `30001..39999`, `40001..49999`; rejects zero, range boundaries, all `2xxxx`, and `50000+`. It pads to 5 decimal digits; Hex pads/truncates to 4 digits.
- `getDataAddress()` leaves Hex/Decimal numeric values unchanged. Modbus maps 0x via `n-1`, 1x via `n-10001`, 3x via `n-30001`, 4x via `n-40001` (the 2x branch is unreachable through the strict setter).
- `getDataAddressNoModbusAltering()` returns the parsed numeric value unchanged.
- Important Niagara quirk preserved in tests: `isValid()` accepts `25000`, while `setAddressFromString("25000")` rejects it. Do not silently unify these two contracts.

The first Rust slice in `src/address.rs` and `src/enums.rs` implements these domain rules. It is not yet a complete Modbus driver or acceptance claim.

## Completion ledger

A class is not considered translated merely because it appears in the inventory. Each class/type must be assigned to one of: Rust domain type, Station service/manager, transport/codec, HTML5 engineering surface, migration-only behavior, or explicitly non-portable Baja framework adapter. For each assignment record source class, source methods/fields, Rust target, edge cases, and tests. No feature is marked complete without implementation plus tests.

## Дополнительно восстановленный bytecode-контракт: message/wire layer

Классы ModbusMessageConst, ModbusMessage, ModbusReadRequest, ModbusOutputStream и ModbusInputStream проверены по javap -p -s -c:

- Function codes: FC01/02/03/04 read; FC05/06 single writes; FC15/16 multiple writes; FC20/21 file records; FC23 read/write registers; error response uses function code + 128.
- Niagara constants: max read data 255, max write data 16, message timeout 15000 ms, packet buffer 1024 bytes. Эти значения перенесены как reference constants, не заменены произвольными стандартными пределами.
- ModbusReadRequest.writeRtu() emits unit, function, start address big-endian, quantity big-endian, then CRC bytes.
- ModbusReadRequest.writeAscii() emits colon, uppercase hex payload, LRC, CRLF.
- ModbusReadRequest.writeTcp() emits MBAP transaction ID, protocol ID 0, length 6, unit ID, function, start and quantity.
- ModbusOutputStream.writeInt() writes little-endian; writeWord() writes big-endian. ModbusInputStream.readWord() reads big-endian.
- Niagara calcCRC() returns the CRC value with swapped integer byte significance; its writer emits the standard Modbus RTU wire bytes low-byte first. Regression vector for unit 1 / FC03 / start 0 / quantity 10 is 01 03 00 00 00 0A C5 CD.
- ASCII regression vector for the same request is :01030000000AF2\r\n.
- getResponseMsgSize() calculates bit responses as 5 + ceil(quantity/8), register responses as 5 + 2*quantity, fixed write echoes as 8 bytes, and default response size as 5.

Rust implementation added in src/protocol.rs: read request framing for ASCII/RTU/TCP, LRC/CRC, ASCII decode/validation, response-size calculation, Niagara transaction-ID wrap sequence, and golden-vector tests. Write requests, responses, file records, FC23 and full receive correlation remain separate next slices.

## Additional exact FlexAddress predicates

The Rust port now exposes each Niagara predicate separately: analog, digital, holding, input, coil and status. Important distinction: Niagara's broad digital predicate accepts the 2xxxx band (0 <= n < 30000), even though the stricter setter rejects 20000–29999 and the specific coil/status predicates do not classify it. The Rust API preserves that behavior rather than flattening all address checks into one validator.


## Point Manager UI — точная схема Niagara 4.7

Bytecode BModbusPointManager constructor builds two distinct column sets, not a single shared table:

**Client Point Manager: 23 columns, in source order**

1. Path
2. Name
3. Type
4. Value
5. Enabled
6. Tuning
7. Absolute Address
8. Fault Cause
9. Poll Frequency
10. Data Address
11. Register Type
12. Data Type
13. Status Type
14. Bit Number
15. Beginning Bit
16. Number Of Bits
17. Data Source
18. Number Of Registers
19. Device Facets
20. Point Facets
21. Conversion
22. Device Value (proxy readValue)
23. Execution Result (proxy writeValue)

**Slave Point Manager: 20 columns, in source order**

1. Path
2. Name
3. Type
4. Value
5. Enabled
6. Tuning
7. Poll Frequency
8. Data Address
9. Fault Cause
10. Register Type
11. Data Type
12. Status Type
13. Bit Number
14. Beginning Bit
15. Number Of Bits
16. Device Facets
17. Point Facets
18. Conversion
19. Device Value
20. Execution Result

The Add Point dialog initializes count to 1, address format to Modbus, and data type to Niagara's default Integer enum. The dialog offers a point type selector, count, FlexAddress editor, and data-type selector. Point creation selects the native Baja point class and corresponding proxy extension (Boolean/Numeric/String, RegisterBit, EnumBits, NumericBits); AVIC must map those to Station Point data types and Rust proxy/config objects.

The client and slave tables differ deliberately: client includes Absolute Address, Fault Cause, Poll Frequency, Data Address, Data Source and Number of Registers; server/slave omits Absolute Address and Data Source/Number of Registers and has its own register mapping behavior. Preserve the source ordering and field semantics in the HTML5 Point Manager rather than reducing this to a generic point list.


## Poll Config and Server Register Ranges — bytecode findings

### Client Poll Config Entry / Table

BDevicePollConfigEntry defaults and constraints recovered from its static initializer:

- enabled = true
- startAddress = default FlexAddress
- dataType = holdingRegister
- consecutivePointsToPoll = 0, facets range 0..9999
- readGroupSize = 1, facets range 1..2
- readStatus = BCommStatus(-2) (not active)
- a private byteArray is a runtime cache, not a user-facing configuration property.

validateAddress() auto-selects register type from Modbus FlexAddress: 4xxxx → holdingRegister, 3xxxx → inputRegister, 0xxxx → discreteCoil, 1xxxx → discreteInput. It leaves the configured type unchanged when the address is not in one of these four specific bands.

BDevicePollConfigTable.doLearnOptimumDevicePollConfig(replaceExistingEntries) asks its parent client device for getOptimumDevicePollConfigEntryList(); if replacement is requested it clears current entries first, then appends the computed entries. The table exposes active and possible entry groups separately for input registers, holding registers, binary coils and binary inputs. This is not a generic interval list: preserve those four register classes and the replace/append semantics.

BModbusClientDevice.getOptimumDevicePollConfigEntryList() groups point addresses independently by register class after sorting absolute data addresses. It recognizes multi-register numeric values (Long/Float) and String points as occupying adjacent addresses, then groups contiguous addresses (difference exactly 1) into a poll entry; the constructed entry is enabled, uses readGroupSize=1, and carries the consecutive run length. A single isolated address is not emitted as an optimum group. Preserve this Niagara behavior and verify its consequences against a Niagara station before changing it.

### Server Register Range Entry / Table

BModbusRegisterRangeEntry defaults:

- enabled = true
- criticalData = false
- startingAddressOffset = 1
- size = 64
- offset and size are positive integer properties with upper bound 2147483647.

containsAddress(x) is true only when enabled and offset <= x <= offset + size - 1 (inclusive). BModbusRegisterRangeTable.containsAddress() scans enabled entries. getValidAddressArray() expands enabled ranges into unique zero-based addresses: for each configured offset, it adds offset-1 through offset+size-2, removes duplicates and sorts ascending. This is an observable Niagara server mapping convention and must be preserved in the Rust server register image.

The range entry also persists register data as a BBlob; criticalData changes the persisted byte layout from one byte per address to two bytes per address. The exact persisted-data layout and restore path are still under bytecode review; do not mark server persistence complete until that format is reproduced and round-trip tested.


## Client Device / Config defaults and address-base selection

BModbusConfig bytecode confirms these defaults:

- overrideNetwork = false
- floatByteOrder = order3210
- longByteOrder = order3210

Important distinction: BDataByteOrderEnum.DEFAULT itself is order1032; the BModbusConfig properties explicitly initialize to order3210. The Rust enum default and the Rust config default must therefore remain different.

BModbusClientConfig adds useForceMultipleCoil=false and usePresetMultipleRegister=false.

BModbusClientDevice initializes:
- modbusConfig = new BModbusClientConfig
- pingAddress = default FlexAddress (Hex, "0")
- pingAddressDataType = integerType
- pingAddressRegType = holding
- pollFrequency = BPollFrequency.normal
- inputRegisterBaseAddress, holdingRegisterBaseAddress, coilStatusBaseAddress and inputStatusBaseAddress = default FlexAddress (Hex, "0")
- devicePollConfig = new BDevicePollConfigTable
- points = new BModbusClientPointDeviceExt

getRegisterBaseAddressFromType selects the matching per-device base address and returns its FlexAddress.getDataAddress(): holding/input/coil/discrete-input are separate. It does not collapse all point addresses into one base offset. These defaults and the per-register base-address selection are represented by ClientDeviceConfig in the Rust crate.


## Write Request classes and client polling optimizer

ModbusWriteRequest.formatMessage() bytecode establishes the supported write layouts:

- FC05 and FC06 write exactly two data bytes after unit/function/start address.
- FC15 and FC16 write quantity (two bytes), one-byte data length, then the full data array.
- TCP wraps the resulting payload in MBAP: transaction ID big-endian, protocol ID zero, payload length big-endian, then payload.
- ASCII appends LRC and applies the same colon/uppercase-hex/CRLF envelope; RTU appends Niagara's CRC bytes.
- The source writes the byte-count as a Java byte (low 8 bits); the Rust port preserves that narrowing behavior. Short FC05/FC06 data is surfaced as an explicit Rust error instead of allowing an array-bounds exception.

The Rust WriteRequest codec now covers FC05, FC06, FC15 and FC16 for ASCII/RTU/TCP. FC20/FC21 file records and FC23 read/write remain separate message types.

The client optimizer is now represented by OptimumPollPoint + build_optimum_poll_config(). It expands Long/Float to two addresses, String to numberRegisters addresses, sorts and groups addresses separately by register kind, and emits only contiguous runs of at least two addresses. The start reference is restored by register family (40001/30001/1/10001 plus the zero-based data address); entries are enabled and readGroupSize=1. The source advances over duplicate absolute addresses without incrementing the contiguous-run count; the Rust optimizer now mirrors that behavior and has a regression test.


## Class-by-class target assignment ledger

This ledger prevents a false “translated” claim based only on class inventory. Every registered Baja type and class file must end in one of these target categories:

| Niagara source family | Rust / AVIC target | Current state |
|---|---|---|
| modbusCore-rt address + enums | address.rs, enums.rs | Initial behavior port + tests |
| modbusCore-rt messages/streams | protocol.rs | Read/write ASCII/RTU/TCP framing; response parsing and remaining FCs open |
| modbusCore-rt client config/poll table | config.rs | Defaults, status, address validation, interval containment and contiguous optimizer |
| modbusCore-rt server range/device | server.rs | Range table, default entry model, persisted-data encoding; live register image and FC handlers open |
| modbusCore-rt client proxy extensions | future proxy.rs / Station Point Runtime | Not started |
| modbusCore-rt server proxy extensions | future server_points.rs / Station Point Runtime | Not started |
| modbusCore-rt file records / FC23 | future file_record.rs / protocol.rs | Not started |
| modbusTcp-rt | future tcp.rs + TcpClientDeviceConfig | Bytecode defaults inspected; transport/session lifecycle not started |
| modbusAsync-rt | future async_serial.rs + AsyncSerialNetworkConfig | Bytecode defaults inspected; transport/timing engine not started |
| modbusSlave-rt | future serial_slave.rs | Bytecode defaults inspected; server serial lifecycle not started |
| modbusTcpSlave-rt | future tcp_server.rs + TcpSlaveNetworkConfig | Bytecode defaults inspected; server socket lifecycle not started |
| modbusCore-wb | HTML5 Device Manager + Client/Server Point Manager | 23-column client and 20-column slave tables mapped; UI not started |
| modbusTcp-wb / modbusAsync-wb / modbusSlave-wb / modbusTcpSlave-wb | HTML5 network/device managers | Types catalogued; UI actions and forms not started |
| modbusTcpSlaveMigrator-wb | one-time Rust migration utility, if AVIC needs it | Not started; not part of runtime |

Completion rule: for each source class, record its properties, defaults, public/protected methods, state transitions, error paths, and persistence format; map it to one Rust/HTML5 target; then add behavior tests. A class is not complete until its method behavior and edge cases are represented. A Baja base class with no AVIC equivalent is mapped to an explicit Station service contract, not copied as a Java framework shim.

## Separate Niagara transport profiles — extracted defaults

The source bytecode distinguishes these profiles and they must not be collapsed into a single “serial/tcp mode” switch:

- TCP client network: socketOptionTimeout = 1 minute.
- TCP client device: deviceAddress = 1 (property range 0..255), ipAddress placeholder "###.###.###.###", port = 502, socketStatus = closed, disableTransactionIdCheck = false, maxTransactionId = 65535.
- TCP gateway: separate gateway object with ipAddress placeholder, port 502 and socketStatus closed.
- Async serial network: interMessageDelay = 0 ms, maxRxInterCharacterDelay = 50 ms, minRxFrameEnd = 20 ms, rxPriority = false, data mode RTU, snifferMode = false, RTU sniffer buffer size = 8.
- Async serial device: data mode = useNetworkDataMode.
- Serial Slave network: interMessageDelay = 0 ms, data mode RTU, snifferMode = false; serial port configuration is a separate Baja helper object.
- TCP Slave network: port = 502, socket timeout = 30000 ms, maximum connections = 5 (range 1..100), current connections = 0.
- TCP Slave device: deviceAddress = 1 (property range 0..255).
- Base Modbus device: deviceAddress = 1 (property range 1..247); common ModbusConfig is attached to each device.
- Server device: four separate range tables (coils, status/discrete inputs, holding registers, input registers); each starts with one enabled range offset=1,size=64.

Data mode enum ordinals are ASCII=0, RTU=1; per-device mode is useNetworkDataMode=0, ASCII=1, RTU=2. TCP socket status ordinals are closed=0, openPending=1, openFailed=2, opened=3. These are Niagara enum ordinals, not arbitrary AVIC status values.


## Exact bytecode extraction completed — all Modbus JARs

The source archive was reopened from the project Library, not reconstructed from prior notes. All 11 Modbus JARs were extracted again:

| JAR | Class files |
|---|---:|
| modbusCore-rt | 95 |
| modbusCore-wb | 19 |
| modbusTcp-rt | 11 |
| modbusTcp-wb | 4 |
| modbusAsync-rt | 6 |
| modbusAsync-wb | 2 |
| modbusSlave-rt | 7 |
| modbusSlave-wb | 2 |
| modbusTcpSlave-rt | 8 |
| modbusTcpSlave-wb | 2 |
| modbusTcpSlaveMigrator-wb | 1 |
| **Total** | **157** |

All 157 classes were inspected with javap private/public member signatures and constants; all were also disassembled with JVM bytecode instructions. The complete member-signature inventory is in NIAGARA_MODBUS_BYTECODE_METHOD_INVENTORY_RU.md. This proves structural extraction, not completion of the Rust port. Method bodies must be translated in dependency order and tested before marking any class complete.

## First method-level transport port: ModbusAsyncRxDriver

The Rust SerialRx state machine implements the bytecode behavior for:
- RTU: ignore bytes until configured frame-start byte; collect the expected response length; when the function byte has its exception bit set, override response length to four bytes.
- ASCII: wait for ':'; collect through LF; if another ':' arrives during a partial frame, discard the partial frame and restart at that colon.
- RTU sniffer mode: collect the configured fixed-size byte window.
- EOF/inter-character timeout: a zero configured timeout disables partial-frame timeout; ASCII uses 1000 ms when timeout checking is enabled; a strictly greater elapsed delay drops a partial message.
- isRxInProcess: compare elapsed time from last received character with minRxFrameEnd.

Rust unit tests cover the above framing cases. Remaining differences to close in the production adapter: serial stream lifecycle/thread cancellation, exact Niagara monotonic tick source, receive buffer capacity semantics, and synchronization in setFrameStart while an RX operation is active. These must be handled by the Rust async serial transport integration, not hidden inside the pure framing state machine.


## Response decoding port — latest implementation slice

Added a typed response decoder API in `avic-modbus::protocol`:
- RTU complete-frame decoder verifies Niagara-compatible CRC before PDU decoding.
- ASCII complete-frame decoder verifies colon/CRLF envelope, hex and LRC.
- TCP complete-frame decoder verifies transaction ID, protocol ID zero, MBAP length, unit ID and function code.
- PDU decoder covers bit reads (FC01/02), register reads (FC03/04), write echoes (FC05/06/15/16), combined write/read register response (FC23), file-record response envelope (FC20/21), and Modbus exception responses.
- Byte-count, unit-ID, function-code, MBAP, transaction-ID and exception failures are distinct typed errors.
- Raw register/bit bytes are retained in wire order. Point data type, byte/word order, string conversion and quality mapping remain a separate proxy-extension layer and are not falsely marked complete.

Regression tests added for RTU register reads, TCP response/transaction mismatch, ASCII bit reads, exception response and invalid byte count. These tests are committed but CI has not yet completed on the latest head.


## Client point conversion port — bytecode verified

Reopened `modbusCore-rt.jar` and disassembled the actual client proxy and response classes with `javap -p -c -constants`. The new `point_data.rs` is based on those instruction sequences, not on generic Modbus assumptions.

Verified Niagara enum ordinals:
- `BDataTypeEnum`: integerType=0, longType=1, floatType=2, signedInteger=3, unsignedLong=4; default integerType.
- `BRegisterTypeEnum`: holding=0, input=1; default holding.
- Numeric proxy register count: integer/signed integer = 1; long/float/unsigned long = 2.

Verified `ModbusResponse.getRegister/getFloat` byte ordering:
- 16-bit integer uses normal byte order or byte reversal selected by device `isLong3210Order()`.
- 32-bit integer in the legacy non-3210 mode swaps the two register words while preserving bytes inside each word; 3210 mode reverses all four bytes.
- Float uses the corresponding float-order flag and the same 32-bit word arrangement.
- SignedInteger sign-extends 16 bits; Long is signed 32-bit; UnsignedLong remains unsigned 32-bit.
- RegisterBit extracts an LSB-indexed bit from a 16-bit register.

Implemented public Rust helpers for Niagara ordinal mapping, register span, 16/32-bit conversion, float conversion, signed/unsigned numeric interpretation, register-bit and status-bit extraction. Unit tests cover byte-order permutations, signedness, ordinals, spans, bit indexing, and short payload errors.

Still open at the proxy layer: string encoding/termination/padding, enum-bits and numeric-bits behavior, writable-point duplicate-address rules, write value serialization, quality/stale transitions, poll subscription lifecycle and Station runtime integration. Those require their own bytecode-class passes and must not be treated as done by the numeric helper.


### Точная сериализация команд Numeric и RegisterBit (bytecode)

Проверены `BModbusClientNumericProxyExt.updateOutput()`, `setIntegerByteArray()`, `setLongByteArray()`, `setFloatByteArray()` и writable-ветка `BModbusClientRegisterBitProxyExt.updateOutput()` через `javap -p -c -constants`.

- Numeric: округление половины от нуля, затем насыщение в диапазон типа; Integer = 0..65535, SignedInteger = -32768..32767, Long = signed 32-bit, UnsignedLong = 0..4294967295.
- Long/Float byte order: 3210 = обычный big-endian 4-byte порядок; legacy mode = перестановка 16-bit слов, байты внутри слова сохраняются.
- Float использует Java `Float.floatToIntBits` семантику, включая канонизацию NaN.
- RegisterBit writable — не Modbus coil: сначала читает весь holding/input register (FC03/FC04), меняет один LSB-indexed bit, затем пишет полный 16-bit register через FC06 или FC16 (по настройке устройства). При ошибке чтения запись не выполняется; исключение write code 5 трактуется как pending/accepted в Niagara.
- Rust добавил чистые функции `encode_numeric`, `update_register_bit`, `register_bit_write_function` и регрессионные тесты. Это ещё не Station command path и не end-to-end запись на устройство.

### Дополнительный крупный перенос: String / Numeric Bits / Enum Bits

Байткод `BModbusClientStringProxyExt`, `BModbusStringRecord`, `ModbusResponse.getString`, `BModbusClientNumericBitsProxyExt` и `BModbusClientEnumBitsProxyExt` разобран отдельно.

- String proxy — read-only, читает holding registers FC03, число регистров задаёт `numberRegisters`; при нулевом ответе Niagara создаёт ошибку exception 9. Ошибка разбора строки переводится в readFail.
- `ModbusResponse.getString(n)` требует фактический byteCount не меньше n, иначе бросает IllegalArgumentException; строка строится из ровно byteCount байтов, без автоматического trim.
- String write record — фиксированный буфер `2 * numberRegisters`, входные байты копируются с начала, лишнее отсекается, остаток заполняется заданным pad byte; null pad означает NUL.
- NumericBits извлекает поле как `(register & mask) >> beginningBit`; при выходе за границу 16 бит Niagara логирует ошибку и меняет numberOfBits на `16 - beginningBit`.
- EnumBits ограничивает ordinal маской поля до начала IO; merge сохраняет биты вне маски.
- Rust добавил сериализацию/паддинг строковых байтов, bitfield extract/merge, clamp ширины и guard ordinal. Кодировка Java `String.getBytes()` зависит от default charset JVM; Rust API принимает уже закодированные байты намеренно, чтобы не подменять charset молча.

Ограничение текущего среза: полный String Record action/write lifecycle и реальный Station poll/command orchestration ещё не подключены.
