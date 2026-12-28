# Niagara Modbus — bytecode method inventory
Source archive: Niagara 4.7.110.32 niagara.zip. All 11 Modbus JARs were extracted and inspected with `javap -p -constants`; method bodies were separately disassembled with `javap -p -c -constants` (157 class files).
This is a structural inventory, not a claim that every method has already been ported. Synthetic/anonymous classes are included.

## `modbusAsync-rt.jar` — `com.tridium.modbusAsync.BModbusAsyncDevice`
- `public com.tridium.modbusCore.enums.BDeviceDataModeEnum getModbusDataMode();`
- `public void setModbusDataMode(com.tridium.modbusCore.enums.BDeviceDataModeEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusAsync.BModbusAsyncDevice();`
- `public javax.baja.sys.Type getNetworkType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public com.tridium.basicdriver.message.Message sendModbusMessage(com.tridium.basicdriver.message.Message);`
- `public void doPing();`
- `public int getModbusMode();`

## `modbusAsync-rt.jar` — `com.tridium.modbusAsync.BModbusAsyncDeviceFolder`
- `public com.tridium.modbusAsync.BModbusAsyncDeviceFolder();`
- `public javax.baja.sys.Type getType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`

## `modbusAsync-rt.jar` — `com.tridium.modbusAsync.BModbusAsyncNetwork`
- `public javax.baja.sys.BRelTime getInterMessageDelay();`
- `public void setInterMessageDelay(javax.baja.sys.BRelTime);`
- `public javax.baja.sys.BRelTime getMaxRxInterCharacterDelay();`
- `public void setMaxRxInterCharacterDelay(javax.baja.sys.BRelTime);`
- `public javax.baja.sys.BRelTime getMinRxFrameEnd();`
- `public void setMinRxFrameEnd(javax.baja.sys.BRelTime);`
- `public boolean getRxPriority();`
- `public void setRxPriority(boolean);`
- `public javax.baja.serial.BSerialHelper getSerialPortConfig();`
- `public void setSerialPortConfig(javax.baja.serial.BSerialHelper);`
- `public com.tridium.modbusCore.enums.BModbusDataModeEnum getModbusDataMode();`
- `public void setModbusDataMode(com.tridium.modbusCore.enums.BModbusDataModeEnum);`
- `public boolean getSnifferMode();`
- `public void setSnifferMode(boolean);`
- `public int getRtuSnifferModeBufferSize();`
- `public void setRtuSnifferModeBufferSize(int);`
- `public javax.baja.sys.Type getType();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public javax.baja.sys.Type getDeviceType();`
- `public javax.baja.sys.Type getDeviceFolderType();`
- `public final javax.baja.license.Feature getLicenseFeature();`
- `public com.tridium.modbusAsync.BModbusAsyncNetwork();`
- `public int getModbusMode();`
- `public void serviceStarted() throws java.lang.Exception;`
- `public void startComm() throws java.lang.Exception;`
- `public javax.baja.log.Log getLog();`
- `protected com.tridium.basicdriver.comm.Comm makeComm();`
- `public void stopComm() throws java.lang.Exception;`
- `protected void updateLog();`
- `public void reopenPort();`
- `private void restartSerialNetwork() throws java.lang.Exception;`
- `private boolean initializeNetwork();`
- `public boolean isCommActive();`
- `public com.tridium.basicdriver.message.Message sendSync(com.tridium.basicdriver.message.Message, javax.baja.sys.BRelTime, int);`
- `protected void processNameSubscriberEvent(javax.baja.sys.BComponentEvent);`

## `modbusAsync-rt.jar` — `com.tridium.modbusAsync.comm.ModbusAsyncRxDriver`
- `public com.tridium.modbusAsync.comm.ModbusAsyncRxDriver(com.tridium.modbusAsync.BModbusAsyncNetwork);`
- `protected com.tridium.basicdriver.message.ReceivedMessage receive() throws java.lang.Exception;`
- `private boolean processRTUCharacter(int);`
- `private boolean processASCIICharacter(int);`
- `public void setFrameStart(int);`
- `public boolean isRxInProcess();`
- `public void setComType(int);`
- `public void setResponseSize(int);`
- `protected boolean isAsciiProtocol();`
- `private void logTrace(java.lang.String);`

## `modbusAsync-rt.jar` — `com.tridium.modbusAsync.comm.ModbusAsyncSerialComm`
- `public com.tridium.modbusAsync.comm.ModbusAsyncSerialComm(com.tridium.modbusAsync.BModbusAsyncNetwork);`
- `protected boolean started() throws java.lang.Exception;`
- `protected void stopped() throws java.lang.Exception;`
- `public com.tridium.basicdriver.message.Message transmit(com.tridium.basicdriver.message.Message, javax.baja.sys.BRelTime, int) throws com.tridium.basicdriver.util.BasicException;`
- `public void transmitNoResponse(com.tridium.basicdriver.message.Message) throws com.tridium.basicdriver.util.BasicException;`
- `public void receive(com.tridium.basicdriver.message.ReceivedMessage);`
- `protected void performInterMessageDelay();`
- `protected void setReceivedMessageTicks(long);`
- `public javax.baja.serial.BISerialPort getSerialPort();`
- `public java.lang.Thread getRxThread();`

## `modbusAsync-rt.jar` — `com.tridium.modbusAsync.comm.ModbusAsyncTxDriver`
- `public com.tridium.modbusAsync.comm.ModbusAsyncTxDriver();`
- `public void writeMessage(com.tridium.basicdriver.message.Message);`

## `modbusAsync-wb.jar` — `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager$ModbusAsyncModel`
- `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager$ModbusAsyncModel(com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager, com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager);`
- `public javax.baja.workbench.mgr.MgrTypeInfo[] getNewTypes();`
- `public void addCustomModbusColumns(java.util.List);`
- `protected com.tridium.modbusCore.BModbusDevice getModbusDeviceInstance();`

## `modbusAsync-wb.jar` — `com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager`
- `public com.tridium.modbusAsync.ui.BModbusAsyncDeviceManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.workbench.mgr.MgrModel makeModel();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.BModbusDevice`
- `public int getDeviceAddress();`
- `public void setDeviceAddress(int);`
- `public com.tridium.modbusCore.datatypes.BModbusConfig getModbusConfig();`
- `public void setModbusConfig(com.tridium.modbusCore.datatypes.BModbusConfig);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.BModbusDevice();`
- `public boolean isFloat3210Order();`
- `public boolean isLong3210Order();`
- `public com.tridium.modbusCore.BModbusNetwork modbusNet();`
- `public abstract javax.baja.driver.point.BPointDeviceExt getPointDeviceExt();`
- `public void spy(javax.baja.spy.SpyWriter) throws java.lang.Exception;`
- `public final void incrementCrcErrors();`
- `public final void incrementLrcErrors();`
- `public final void incrementTransactionIdErrors();`
- `public int getModbusMode();`
- `public void incrementRequest();`
- `public void incrementTimeouts();`
- `public long getTotalMessages();`
- `public long getTotalCrcErrors();`
- `public long getTotalLrcErrors();`
- `public long getTotalTransactionIdErrors();`
- `public long getTotalTimeouts();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.BModbusNetwork$NameSubscriber`
- `public com.tridium.modbusCore.BModbusNetwork$NameSubscriber(com.tridium.modbusCore.BModbusNetwork, com.tridium.modbusCore.BModbusNetwork);`
- `public void event(javax.baja.sys.BComponentEvent);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.BModbusNetwork`
- `public com.tridium.modbusCore.enums.BDataByteOrderEnum getFloatByteOrder();`
- `public void setFloatByteOrder(com.tridium.modbusCore.enums.BDataByteOrderEnum);`
- `public com.tridium.modbusCore.enums.BDataByteOrderEnum getLongByteOrder();`
- `public void setLongByteOrder(com.tridium.modbusCore.enums.BDataByteOrderEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.BModbusNetwork();`
- `public void serviceStarted() throws java.lang.Exception;`
- `public void serviceStopped() throws java.lang.Exception;`
- `public abstract int getModbusMode();`
- `public javax.baja.log.Log getModbusLog();`
- `protected void updateLog();`
- `protected void processNameSubscriberEvent(javax.baja.sys.BComponentEvent);`
- `protected javax.baja.sys.Subscriber getNameSubscriber();`
- `public void spy(javax.baja.spy.SpyWriter) throws java.lang.Exception;`
- `public final void incrementCrcErrors();`
- `public final void incrementLrcErrors();`
- `public final void incrementTransactionIdErrors();`
- `public final void incrementPartialRxMsgs();`
- `public final long getPartialRxMsgs();`
- `public final long getTotalCrcErrors();`
- `public final long geTotalLrcErrors();`
- `public final long geTotalTransactionIdErrors();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.ModbusErrorCodes`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.ModbusException`
- `public com.tridium.modbusCore.ModbusException(int);`
- `public static java.lang.String errorCodeToString(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusFC23Request`
- `public com.tridium.modbusCore.messages.ModbusFC23Request(int, com.tridium.modbusCore.BModbusDevice);`
- `public com.tridium.modbusCore.messages.ModbusFC23Request(int, com.tridium.modbusCore.BModbusDevice, int, int, int, int, int, int, byte[]);`
- `public int getResponseMsgSize();`
- `public final void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `private com.tridium.modbusCore.messages.ModbusOutputStream formatMessage();`
- `public java.lang.String toDebugString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusInputStream`
- `public com.tridium.modbusCore.messages.ModbusInputStream(byte[]);`
- `public com.tridium.modbusCore.messages.ModbusInputStream(byte[], int, int);`
- `public int getCount();`
- `public int readHexWord();`
- `public int readHexByte();`
- `public int readDigit();`
- `public static byte[] convertAscii2Rtu(byte[]);`
- `public int readWord();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusMessage`
- `public com.tridium.modbusCore.messages.ModbusMessage(int, com.tridium.modbusCore.BModbusDevice);`
- `public void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `public void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `public void write(java.io.OutputStream);`
- `public int getResponseMsgSize();`
- `protected com.tridium.basicdriver.message.Message toResponseAscii(com.tridium.basicdriver.message.ReceivedMessage);`
- `public com.tridium.basicdriver.message.Message toResponse(com.tridium.basicdriver.message.ReceivedMessage);`
- `public java.lang.String toDebugString();`
- `public static int calcLRC(byte[]);`
- `public static boolean verifyLRC(byte[]);`
- `public static int calcCRC(byte[]);`
- `public static boolean verifyCRC(byte[]);`
- `protected int getMaxTransactionId();`
- `protected static int getNextTransactionId(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusMessageConst`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusOutputStream`
- `public com.tridium.modbusCore.messages.ModbusOutputStream();`
- `public com.tridium.modbusCore.messages.ModbusOutputStream(int);`
- `public void write(byte);`
- `public int getCount();`
- `public byte[] toAsciiHexByteArray();`
- `public void writeInt(int);`
- `public void writeWord(int);`
- `public void writeLRC();`
- `public void writeCRC();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusReadExceptionStatusRequest`
- `public com.tridium.modbusCore.messages.ModbusReadExceptionStatusRequest(int, com.tridium.modbusCore.BModbusDevice, int, int);`
- `public final void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `public int getResponseMsgSize();`
- `public com.tridium.basicdriver.message.Message toResponse(com.tridium.basicdriver.message.ReceivedMessage);`
- `public java.lang.String toDebugString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusReadExceptionStatusResponse`
- `public com.tridium.modbusCore.messages.ModbusReadExceptionStatusResponse(int, com.tridium.modbusCore.BModbusDevice, com.tridium.basicdriver.message.ReceivedMessage, int, boolean);`
- `public double getDouble();`
- `public boolean getStatusBit(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusReadFileRequest`
- `public com.tridium.modbusCore.messages.ModbusReadFileRequest(int, com.tridium.modbusCore.BModbusDevice, int, int, int, int);`
- Bytecode: constructor assigns deviceAddress, FC20, fileNumber, startAddress and numberPoints. RTU/ASCII write one subrequest with byte-count 7, reference type 6, file number, start record and record length; TCP writes the equivalent MBAP ADU. `getResponseMsgSize()` returns `7 + 2 * numberPoints`.
- `public final void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `public java.lang.String toDebugString();`
- `public int getResponseMsgSize();`
- `protected com.tridium.basicdriver.message.Message toResponseAscii(com.tridium.basicdriver.message.ReceivedMessage);`
- `public com.tridium.basicdriver.message.Message toResponse(com.tridium.basicdriver.message.ReceivedMessage);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusReadRequest`
- `public com.tridium.modbusCore.messages.ModbusReadRequest(int, com.tridium.modbusCore.BModbusDevice, int, int, int, int);`
- `public final void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `public java.lang.String toDebugString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusReceivedMessage`
- `public com.tridium.modbusCore.messages.ModbusReceivedMessage(byte[], int);`
- `public byte[] getBytes();`
- `public void setBytes(byte[]);`
- `public int getLength();`
- `public void setLength(int);`
- `public java.lang.String toDebugString();`
- `public void setTransactionId(int);`
- `public int getTransactionId();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusResponse`
- `public com.tridium.modbusCore.messages.ModbusResponse(int, com.tridium.modbusCore.BModbusDevice);`
- `public com.tridium.modbusCore.messages.ModbusResponse(int, com.tridium.modbusCore.BModbusDevice, com.tridium.modbusCore.messages.ModbusWriteRequest);`
- `public final void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `public void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `protected com.tridium.modbusCore.messages.ModbusOutputStream formatBaseMessage() throws java.io.IOException;`
- `public boolean isError();`
- `public java.lang.String getString(int);`
- `public boolean getBinary(int);`
- `public long getRegister(int, int);`
- `public long getRegister(int, int, boolean);`
- `public long getRegister(int, int, boolean, boolean);`
- `public float getFloat(int, int, boolean);`
- `public java.lang.String toDebugString();`
- `public java.lang.String getExceptionString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusWriteFileRequest`
- `public com.tridium.modbusCore.messages.ModbusWriteFileRequest(int, com.tridium.modbusCore.BModbusDevice, int, int, int, int, byte[], int, int);`
- Bytecode: constructor stores FC21, fileNumber, startAddress, numberPoints, inputData and inclusive startIdx/endIdx. The RTU/ASCII/TCP writers emit byte-count `7 + (endIdx - startIdx + 1)`, reference type 6, file/range header and exactly the selected inputData slice. `getResponseMsgSize()` returns `12 + 2 * numberPoints`.
- `public final void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `public java.lang.String toDebugString();`
- `public int getResponseMsgSize();`
- `protected com.tridium.basicdriver.message.Message toResponseAscii(com.tridium.basicdriver.message.ReceivedMessage);`
- `public com.tridium.basicdriver.message.Message toResponse(com.tridium.basicdriver.message.ReceivedMessage);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.messages.ModbusWriteRequest`
- `public com.tridium.modbusCore.messages.ModbusWriteRequest(int, com.tridium.modbusCore.BModbusDevice);`
- `public com.tridium.modbusCore.messages.ModbusWriteRequest(int, com.tridium.modbusCore.BModbusDevice, int, int, int, int, byte[]);`
- `public float getFloat(int, int, boolean);`
- `public int getRegister(int, int, boolean);`
- `public final void writeRtu(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeTcp(java.io.OutputStream) throws java.io.IOException;`
- `public final void writeAscii(java.io.OutputStream) throws java.io.IOException;`
- `private com.tridium.modbusCore.messages.ModbusOutputStream formatMessage();`
- `public java.lang.String toDebugString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BEnumBitsPoint`
- `public com.tridium.modbusCore.point.BEnumBitsPoint();`
- `public javax.baja.sys.Type getType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BEnumBitsWritable`
- `public com.tridium.modbusCore.point.BEnumBitsWritable();`
- `public javax.baja.sys.Type getType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BIModbusBooleanProxyExt`
- `public abstract com.tridium.modbusCore.enums.BStatusTypeEnum getStatusType();`
- `public abstract void setStatusType(com.tridium.modbusCore.enums.BStatusTypeEnum);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BIModbusEnumBitsProxyExt`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BIModbusNumericBitsProxyExt`
- `public abstract int getBeginningBit();`
- `public abstract void setBeginningBit(int);`
- `public abstract int getNumberOfBits();`
- `public abstract void setNumberOfBits(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BIModbusNumericProxyExt`
- `public abstract com.tridium.modbusCore.enums.BRegisterTypeEnum getRegType();`
- `public abstract void setRegType(com.tridium.modbusCore.enums.BRegisterTypeEnum);`
- `public abstract com.tridium.modbusCore.enums.BDataTypeEnum getDataType();`
- `public abstract void setDataType(com.tridium.modbusCore.enums.BDataTypeEnum);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BIModbusReadProxyExt`
- `public abstract com.tridium.modbusCore.datatypes.BFlexAddress getAbsoluteAddress();`
- `public abstract void setAbsoluteAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public abstract com.tridium.modbusCore.enums.BDataSourceEnum getDataSource();`
- `public abstract void setDataSource(com.tridium.modbusCore.enums.BDataSourceEnum);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BIModbusRegisterBitProxyExt`
- `public abstract com.tridium.modbusCore.enums.BRegisterTypeEnum getRegType();`
- `public abstract void setRegType(com.tridium.modbusCore.enums.BRegisterTypeEnum);`
- `public abstract int getBitNumber();`
- `public abstract void setBitNumber(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BIModbusStringProxyExt`
- `public abstract int getNumberRegisters();`
- `public abstract void setNumberRegisters(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BModbusProxyExt$1`
- `com.tridium.modbusCore.point.BModbusProxyExt$1();`
- `public boolean equals(java.lang.Object);`
- `public java.lang.String toString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BModbusProxyExt`
- `public com.tridium.modbusCore.point.BModbusProxyExt();`
- `public javax.baja.driver.util.BPollFrequency getPollFrequency();`
- `public void setPollFrequency(javax.baja.driver.util.BPollFrequency);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getDataAddress();`
- `public void setDataAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public void forceRead();`
- `public void forceWrite();`
- `public javax.baja.sys.Type getType();`
- `protected synchronized com.tridium.modbusCore.BModbusNetwork modbusNet();`
- `protected int getDevAddr();`
- `public void poll();`
- `public void read();`
- `public javax.baja.util.IFuture post(javax.baja.sys.Action, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public void doForceRead();`
- `public void doForceWrite();`
- `public void writablePointActionInvoked();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BNumericBitsPoint`
- `public com.tridium.modbusCore.point.BNumericBitsPoint();`
- `public javax.baja.sys.Type getType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BNumericBitsWritable`
- `public com.tridium.modbusCore.point.BNumericBitsWritable();`
- `public javax.baja.sys.Type getType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BRegisterBitPoint`
- `public com.tridium.modbusCore.point.BRegisterBitPoint();`
- `public javax.baja.sys.Type getType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.point.BRegisterBitWritable`
- `public com.tridium.modbusCore.point.BRegisterBitWritable();`
- `public javax.baja.sys.Type getType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BAddressFormatEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BAddressFormatEnum make(int);`
- `public static com.tridium.modbusCore.enums.BAddressFormatEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BAddressFormatEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BDataByteOrderEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BDataByteOrderEnum make(int);`
- `public static com.tridium.modbusCore.enums.BDataByteOrderEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BDataByteOrderEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BDataSourceEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BDataSourceEnum make(int);`
- `public static com.tridium.modbusCore.enums.BDataSourceEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BDataSourceEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BDataTypeEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BDataTypeEnum make(int);`
- `public static com.tridium.modbusCore.enums.BDataTypeEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BDataTypeEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BDeviceDataModeEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BDeviceDataModeEnum make(int);`
- `public static com.tridium.modbusCore.enums.BDeviceDataModeEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BDeviceDataModeEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BModbusDataModeEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BModbusDataModeEnum make(int);`
- `public static com.tridium.modbusCore.enums.BModbusDataModeEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BModbusDataModeEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BRegisterTypeEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BRegisterTypeEnum make(int);`
- `public static com.tridium.modbusCore.enums.BRegisterTypeEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BRegisterTypeEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BRegisterTypesEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BRegisterTypesEnum make(int);`
- `public static com.tridium.modbusCore.enums.BRegisterTypesEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BRegisterTypesEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.enums.BStatusTypeEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.enums.BStatusTypeEnum make(int);`
- `public static com.tridium.modbusCore.enums.BStatusTypeEnum make(java.lang.String);`
- `private com.tridium.modbusCore.enums.BStatusTypeEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.BModbusClientDevice`
- `public com.tridium.modbusCore.client.BModbusClientDevice();`
- `public com.tridium.modbusCore.datatypes.BModbusConfig getModbusConfig();`
- `public void setModbusConfig(com.tridium.modbusCore.datatypes.BModbusConfig);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getPingAddress();`
- `public void setPingAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.enums.BDataTypeEnum getPingAddressDataType();`
- `public void setPingAddressDataType(com.tridium.modbusCore.enums.BDataTypeEnum);`
- `public com.tridium.modbusCore.enums.BRegisterTypeEnum getPingAddressRegType();`
- `public void setPingAddressRegType(com.tridium.modbusCore.enums.BRegisterTypeEnum);`
- `public javax.baja.driver.util.BPollFrequency getPollFrequency();`
- `public void setPollFrequency(javax.baja.driver.util.BPollFrequency);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getInputRegisterBaseAddress();`
- `public void setInputRegisterBaseAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getHoldingRegisterBaseAddress();`
- `public void setHoldingRegisterBaseAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getCoilStatusBaseAddress();`
- `public void setCoilStatusBaseAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getInputStatusBaseAddress();`
- `public void setInputStatusBaseAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable getDevicePollConfig();`
- `public void setDevicePollConfig(com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable);`
- `public com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt getPoints();`
- `public void setPoints(com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt);`
- `public javax.baja.sys.Type getType();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public java.lang.String toString(javax.baja.sys.Context);`
- `public abstract com.tridium.basicdriver.message.Message sendModbusMessage(com.tridium.basicdriver.message.Message);`
- `private void setCommStatusOutput(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry, int);`
- `public void doPing();`
- `private com.tridium.modbusCore.messages.ModbusReadRequest getPingRequest();`
- `public boolean isPresetMultiple();`
- `public boolean isForceMultiple();`
- `public int getPointAddress();`
- `public boolean isHoldingRegisterType();`
- `public boolean isDataTypeInteger();`
- `public boolean isDataTypeLong();`
- `public boolean isDataTypeFloat();`
- `public int getRegisterBaseAddress(javax.baja.sys.BEnum);`
- `protected int getRegisterBaseAddressFromType(com.tridium.modbusCore.enums.BRegisterTypesEnum);`
- `private void updateProxyPointSubscriptions();`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getHoldingRegistersReadStatus(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getInputRegistersReadStatus(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getBinaryCoilsReadStatus(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getBinaryInputsReadStatus(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] getHoldingRegisterValues(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] getInputRegisterValues(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] getCoilStatusValues(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] getInputStatusValues(int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] readRegisters(int, int, int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] readStatusRegisters(int, int, int, com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry) throws com.tridium.modbusCore.ModbusException;`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getOptimumDevicePollConfigEntryList();`
- `private static int[] sortByAbsoluteAddress(java.util.Vector);`
- `public javax.baja.driver.point.BPointDeviceExt getPointDeviceExt();`
- `public int incrementPingsFailed();`
- `public void resetPingsFailed();`
- `public void addWritableProxy(com.tridium.modbusCore.client.point.BModbusClientProxyExt);`
- `public void removeWritableProxy(com.tridium.modbusCore.client.point.BModbusClientProxyExt);`
- `public boolean writablePointAlreadyExists(com.tridium.modbusCore.client.point.BModbusClientProxyExt);`
- `public void spy(javax.baja.spy.SpyWriter) throws java.lang.Exception;`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.BModbusClientNetwork`
- `public com.tridium.modbusCore.client.BModbusClientNetwork();`
- `public boolean getUsePresetMultipleRegister();`
- `public void setUsePresetMultipleRegister(boolean);`
- `public boolean getUseForceMultipleCoil();`
- `public void setUseForceMultipleCoil(boolean);`
- `public int getMaxFailsUntilDeviceDown();`
- `public void setMaxFailsUntilDeviceDown(int);`
- `public javax.baja.sys.Type getType();`
- `protected com.tridium.modbusCore.client.BModbusClientDevice findDeviceInNetwork(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientBooleanProxyExt`
- `public com.tridium.modbusCore.enums.BStatusTypeEnum getStatusType();`
- `public void setStatusType(com.tridium.modbusCore.enums.BStatusTypeEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.point.BModbusClientBooleanProxyExt();`
- `public void started() throws java.lang.Exception;`
- `public javax.baja.driver.point.BReadWriteMode getMode();`
- `public void read();`
- `public void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setBinaryOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public javax.baja.sys.BEnum getRegisterType();`
- `public int determineNumRegisters();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public boolean isCoilStatusType();`
- `public void devicePoll(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry);`
- `public void doWrite(javax.baja.status.BStatusValue);`
- `private boolean updateOutput(javax.baja.status.BStatusValue);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientEnumBitsProxyExt`
- `public com.tridium.modbusCore.client.point.BModbusClientEnumBitsProxyExt();`
- `public javax.baja.sys.Type getType();`
- `public void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setIntegerOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `private void setFloatOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `public boolean updateOutput(javax.baja.status.BStatusValue);`
- `private javax.baja.sys.BEnum getEnum(int);`
- `public float mergeBitsValue(float, float);`
- `public float mergeBitsValue(int, float);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientNumericBitsProxyExt`
- `public com.tridium.modbusCore.client.point.BModbusClientNumericBitsProxyExt();`
- `public int getBeginningBit();`
- `public void setBeginningBit(int);`
- `public int getNumberOfBits();`
- `public void setNumberOfBits(int);`
- `public javax.baja.sys.Type getType();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void started() throws java.lang.Exception;`
- `public void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setIntegerOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `private void setFloatOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `public boolean updateOutput(javax.baja.status.BStatusValue);`
- `public boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public void checkBitFieldSize();`
- `public float getBitsValue(float);`
- `public int getBitsValue(int);`
- `public float mergeBitsValue(float, float);`
- `public float mergeBitsValue(int, float);`
- `public int getMask();`
- `public int getRegisterMask();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientNumericProxyExt`
- `public com.tridium.modbusCore.enums.BRegisterTypeEnum getRegType();`
- `public void setRegType(com.tridium.modbusCore.enums.BRegisterTypeEnum);`
- `public com.tridium.modbusCore.enums.BDataTypeEnum getDataType();`
- `public void setDataType(com.tridium.modbusCore.enums.BDataTypeEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.point.BModbusClientNumericProxyExt();`
- `public void started() throws java.lang.Exception;`
- `public javax.baja.driver.point.BReadWriteMode getMode();`
- `public void read();`
- `public void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setIntegerOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `private void setFloatOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public javax.baja.sys.BEnum getRegisterType();`
- `public int determineNumRegisters();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public boolean isHoldingRegisterType();`
- `public boolean isDataTypeInteger();`
- `public boolean isDataTypeLong();`
- `public boolean isDataTypeFloat();`
- `public boolean isDataTypeSigned();`
- `public void devicePoll(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry);`
- `public void doWrite(javax.baja.status.BStatusValue);`
- `public boolean updateOutput(javax.baja.status.BStatusValue);`
- `protected byte[] setIntegerByteArray(double);`
- `protected byte[] setLongByteArray(double);`
- `protected byte[] setFloatByteArray(double);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt`
- `public com.tridium.modbusCore.client.point.BModbusClientPointDeviceExt();`
- `public javax.baja.sys.Type getType();`
- `public javax.baja.sys.Type getDeviceType();`
- `public javax.baja.sys.Type getProxyExtType();`
- `public javax.baja.sys.Type getPointFolderType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientPointFolder`
- `public com.tridium.modbusCore.client.point.BModbusClientPointFolder();`
- `public javax.baja.sys.Type getType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientPollGroup`
- `public com.tridium.modbusCore.client.point.BModbusClientPollGroup();`
- `public javax.baja.sys.Type getType();`
- `public void poll();`
- `public java.lang.String toString(javax.baja.sys.Context);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientProxyExt`
- `public com.tridium.modbusCore.client.point.BModbusClientProxyExt();`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getAbsoluteAddress();`
- `public void setAbsoluteAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.enums.BDataSourceEnum getDataSource();`
- `public void setDataSource(com.tridium.modbusCore.enums.BDataSourceEnum);`
- `public javax.baja.sys.Type getType();`
- `public java.lang.Object getPollGroupCode();`
- `public javax.baja.sys.Type getPollGroupType();`
- `public javax.baja.sys.Type getDeviceExtType();`
- `public boolean write(javax.baja.sys.Context) throws java.lang.Exception;`
- `public void readSubscribed(javax.baja.sys.Context) throws java.lang.Exception;`
- `public void readUnsubscribed(javax.baja.sys.Context) throws java.lang.Exception;`
- `public void adjustPollSubscription();`
- `public void started() throws java.lang.Exception;`
- `public void stopped() throws java.lang.Exception;`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void setCurrentAbsoluteAddress();`
- `public void poll();`
- `public boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public abstract void devicePoll(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry);`
- `public abstract com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public abstract javax.baja.sys.BEnum getRegisterType();`
- `public abstract int determineNumRegisters();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientRegisterBitProxyExt`
- `public com.tridium.modbusCore.enums.BRegisterTypeEnum getRegType();`
- `public void setRegType(com.tridium.modbusCore.enums.BRegisterTypeEnum);`
- `public int getBitNumber();`
- `public void setBitNumber(int);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.point.BModbusClientRegisterBitProxyExt();`
- `public void started() throws java.lang.Exception;`
- `public javax.baja.driver.point.BReadWriteMode getMode();`
- `public void read();`
- `public void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setBinaryOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public javax.baja.sys.BEnum getRegisterType();`
- `public int determineNumRegisters();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public boolean isHoldingRegisterType();`
- `public void devicePoll(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry);`
- `public void doWrite(javax.baja.status.BStatusValue);`
- `public boolean updateOutput(javax.baja.status.BStatusValue);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.point.BModbusClientStringProxyExt`
- `public int getNumberRegisters();`
- `public void setNumberRegisters(int);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.point.BModbusClientStringProxyExt();`
- `public javax.baja.driver.point.BReadWriteMode getMode();`
- `public void read();`
- `public void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setStringOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public javax.baja.sys.BEnum getRegisterType();`
- `public int determineNumRegisters();`
- `public boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public void devicePoll(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry);`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.enums.BCommStatusEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.client.enums.BCommStatusEnum make(int);`
- `public static com.tridium.modbusCore.client.enums.BCommStatusEnum make(java.lang.String);`
- `private com.tridium.modbusCore.client.enums.BCommStatusEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.enums.BReplaceExistingEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusCore.client.enums.BReplaceExistingEnum make(int);`
- `public static com.tridium.modbusCore.client.enums.BReplaceExistingEnum make(java.lang.String);`
- `private com.tridium.modbusCore.client.enums.BReplaceExistingEnum(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BCommStatus`
- `public int getErrorCode();`
- `public void setErrorCode(int);`
- `public com.tridium.modbusCore.client.enums.BCommStatusEnum getErrorDescription();`
- `public void setErrorDescription(com.tridium.modbusCore.client.enums.BCommStatusEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus();`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus(int);`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus(com.tridium.modbusCore.client.datatypes.BCommStatus);`
- `public java.lang.String toDebugString();`
- `public java.lang.String toString(javax.baja.sys.Context);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry`
- `public boolean getEnabled();`
- `public void setEnabled(boolean);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getStartAddress();`
- `public void setStartAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum getDataType();`
- `public void setDataType(com.tridium.modbusCore.enums.BRegisterTypesEnum);`
- `public int getConsecutivePointsToPoll();`
- `public void setConsecutivePointsToPoll(int);`
- `public int getReadGroupSize();`
- `public void setReadGroupSize(int);`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getReadStatus();`
- `public void setReadStatus(com.tridium.modbusCore.client.datatypes.BCommStatus);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry(boolean, com.tridium.modbusCore.enums.BRegisterTypesEnum, com.tridium.modbusCore.datatypes.BFlexAddress, int, int);`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry);`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public java.lang.String toString(javax.baja.sys.Context);`
- `public java.lang.String toDebugString();`
- `public com.tridium.modbusCore.client.BModbusClientDevice getDevice();`
- `public void validateAddress();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void setByteArray(byte[]);`
- `public byte[] getByteArray();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable`
- `public void learnOptimumDevicePollConfig(com.tridium.modbusCore.client.enums.BReplaceExistingEnum);`
- `public void clear();`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigTable();`
- `public synchronized com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getDevicePollConfigList();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getActiveInputRegisterPollEntries();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getActiveHoldingRegisterPollEntries();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getActiveBinaryCoilPollEntries();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getActiveBinaryInputPollEntries();`
- `public synchronized com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getPossibleInputRegisterPollEntries();`
- `public synchronized com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getPossibleHoldingRegisterPollEntries();`
- `public synchronized com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getPossibleBinaryCoilPollEntries();`
- `public synchronized com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[] getPossibleBinaryInputPollEntries();`
- `public com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry isRegisterDevicePolled(com.tridium.modbusCore.enums.BRegisterTypesEnum, com.tridium.modbusCore.datatypes.BFlexAddress, int);`
- `public static com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry findPollConfigEntry(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[], int, int);`
- `public void addEntry(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry);`
- `public void clearEntries();`
- `public void setDevicePollConfigList(com.tridium.modbusCore.client.datatypes.BDevicePollConfigEntry[]);`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void removed(javax.baja.sys.Property, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public void added(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void doLearnOptimumDevicePollConfig(com.tridium.modbusCore.client.enums.BReplaceExistingEnum);`
- `public void doClear();`
- `private com.tridium.modbusCore.client.BModbusClientDevice getDevice();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientConfig`
- `public boolean getUseForceMultipleCoil();`
- `public void setUseForceMultipleCoil(boolean);`
- `public boolean getUsePresetMultipleRegister();`
- `public void setUsePresetMultipleRegister(boolean);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientConfig();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientExceptionStatus`
- `public javax.baja.status.BStatus getStatus();`
- `public void setStatus(javax.baja.status.BStatus);`
- `public boolean getEnabled();`
- `public void setEnabled(boolean);`
- `public java.lang.String getFaultCause();`
- `public void setFaultCause(java.lang.String);`
- `public javax.baja.driver.util.BPollFrequency getPollFrequency();`
- `public void setPollFrequency(javax.baja.driver.util.BPollFrequency);`
- `public int getBytesReturned();`
- `public void setBytesReturned(int);`
- `public javax.baja.sys.BAbsTime getLastSuccessfulRead();`
- `public void setLastSuccessfulRead(javax.baja.sys.BAbsTime);`
- `public javax.baja.sys.BAbsTime getLastFailedRead();`
- `public void setLastFailedRead(javax.baja.sys.BAbsTime);`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getReadStatus();`
- `public void setReadStatus(com.tridium.modbusCore.client.datatypes.BCommStatus);`
- `public javax.baja.status.BStatusNumeric getOut();`
- `public void setOut(javax.baja.status.BStatusNumeric);`
- `public javax.baja.status.BStatusBoolean getBit0();`
- `public void setBit0(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit1();`
- `public void setBit1(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit2();`
- `public void setBit2(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit3();`
- `public void setBit3(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit4();`
- `public void setBit4(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit5();`
- `public void setBit5(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit6();`
- `public void setBit6(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit7();`
- `public void setBit7(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit8();`
- `public void setBit8(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit9();`
- `public void setBit9(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit10();`
- `public void setBit10(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit11();`
- `public void setBit11(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit12();`
- `public void setBit12(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit13();`
- `public void setBit13(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit14();`
- `public void setBit14(javax.baja.status.BStatusBoolean);`
- `public javax.baja.status.BStatusBoolean getBit15();`
- `public void setBit15(javax.baja.status.BStatusBoolean);`
- `public void poll();`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientExceptionStatus();`
- `public void stopped() throws java.lang.Exception;`
- `public com.tridium.modbusCore.client.BModbusClientNetwork getNetwork();`
- `public com.tridium.modbusCore.client.BModbusClientDevice getDevice();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void subscribed();`
- `public void unsubscribed();`
- `public javax.baja.util.IFuture post(javax.baja.sys.Action, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public void doPoll();`
- `private void pollForData(com.tridium.modbusCore.client.BModbusClientDevice);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil`
- `public boolean getValue();`
- `public void setValue(boolean);`
- `public javax.baja.sys.BAbsTime getLastSuccessfulWrite();`
- `public void setLastSuccessfulWrite(javax.baja.sys.BAbsTime);`
- `public javax.baja.sys.BAbsTime getLastFailedWrite();`
- `public void setLastFailedWrite(javax.baja.sys.BAbsTime);`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getWriteStatus();`
- `public void setWriteStatus(com.tridium.modbusCore.client.datatypes.BCommStatus);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void processMessage(com.tridium.basicdriver.message.Message);`
- `public void setLastChild(boolean);`
- `public java.lang.String toString(javax.baja.sys.Context);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoils`
- `public void addPresetCoilValue(com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoils();`
- `public void writePresetValues();`
- `protected javax.baja.sys.Property getBaseAddressProperty();`
- `protected boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public void doAddPresetCoilValue(com.tridium.modbusCore.client.datatypes.BModbusClientPresetCoil);`
- `public void processMessage(com.tridium.basicdriver.message.Message);`
- `public void computeStatus(boolean);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$BaseAddressSubscriber`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$BaseAddressSubscriber(com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent);`
- `public void event(javax.baja.sys.BComponentEvent);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$ModbusClientWriteRequest`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent$ModbusClientWriteRequest(com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent, com.tridium.modbusCore.messages.ModbusWriteRequest, com.tridium.basicdriver.MessageListener);`
- `public void run();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent();`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getStartingAddress();`
- `public void setStartingAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress getAbsoluteStartingAddress();`
- `public void setAbsoluteStartingAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public javax.baja.status.BStatus getStatus();`
- `public void setStatus(javax.baja.status.BStatus);`
- `public boolean getWriteOnInputChange();`
- `public void setWriteOnInputChange(boolean);`
- `public void write();`
- `public void fireWriteSuccessful(javax.baja.sys.BValue);`
- `public javax.baja.sys.Type getType();`
- `public void started() throws java.lang.Exception;`
- `public void stopped() throws java.lang.Exception;`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public javax.baja.util.IFuture post(javax.baja.sys.Action, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `private void setCurrentAbsoluteAddress();`
- `public void doWrite();`
- `protected abstract void writePresetValues();`
- `protected abstract javax.baja.sys.Property getBaseAddressProperty();`
- `protected abstract boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public void setStatusFault(boolean);`
- `public boolean isDown();`
- `public boolean isDisabled();`
- `public com.tridium.modbusCore.client.BModbusClientDevice getDevice();`
- `public com.tridium.modbusCore.client.BModbusClientNetwork getNetwork();`
- `static void access$000(com.tridium.modbusCore.client.datatypes.BModbusClientPresetComponent);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister`
- `public float getValue();`
- `public void setValue(float);`
- `public javax.baja.sys.BAbsTime getLastSuccessfulWrite();`
- `public void setLastSuccessfulWrite(javax.baja.sys.BAbsTime);`
- `public javax.baja.sys.BAbsTime getLastFailedWrite();`
- `public void setLastFailedWrite(javax.baja.sys.BAbsTime);`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getWriteStatus();`
- `public void setWriteStatus(com.tridium.modbusCore.client.datatypes.BCommStatus);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void processMessage(com.tridium.basicdriver.message.Message);`
- `public void setLastChild(boolean);`
- `public java.lang.String toString(javax.baja.sys.Context);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters$ModbusWriteFloatRequest`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters$ModbusWriteFloatRequest(com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters, com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister, com.tridium.modbusCore.messages.ModbusWriteRequest, byte[], boolean);`
- `public void run();`
- `public int hashCode();`
- `public boolean equals(java.lang.Object);`
- `public java.lang.Object getCoalesceKey();`
- `public javax.baja.util.ICoalesceable coalesce(javax.baja.util.ICoalesceable);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters`
- `public com.tridium.modbusCore.enums.BDataTypeEnum getDataType();`
- `public void setDataType(com.tridium.modbusCore.enums.BDataTypeEnum);`
- `public void addPresetRegisterValue(com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegisters();`
- `public void writePresetValues();`
- `protected javax.baja.sys.Property getBaseAddressProperty();`
- `protected boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public void doAddPresetRegisterValue(com.tridium.modbusCore.client.datatypes.BModbusClientPresetRegister);`
- `public void processMessage(com.tridium.basicdriver.message.Message);`
- `public void computeStatus(boolean);`
- `private boolean isDataTypeInteger();`
- `private boolean isDataTypeLong();`
- `private boolean isDataTypeFloat();`
- `private boolean isDataTypeSigned();`
- `private byte[] setIntegerByteArray(float);`
- `private byte[] setLongByteArray(float);`
- `private byte[] setFloatByteArray(float);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.client.datatypes.BModbusClientStringRecord`
- `public javax.baja.sys.BAbsTime getLastSuccessfulWrite();`
- `public void setLastSuccessfulWrite(javax.baja.sys.BAbsTime);`
- `public javax.baja.sys.BAbsTime getLastFailedWrite();`
- `public void setLastFailedWrite(javax.baja.sys.BAbsTime);`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getWriteStatus();`
- `public void setWriteStatus(com.tridium.modbusCore.client.datatypes.BCommStatus);`
- `public javax.baja.sys.BAbsTime getLastSuccessfulRead();`
- `public void setLastSuccessfulRead(javax.baja.sys.BAbsTime);`
- `public javax.baja.sys.BAbsTime getLastFailedRead();`
- `public void setLastFailedRead(javax.baja.sys.BAbsTime);`
- `public com.tridium.modbusCore.client.datatypes.BCommStatus getReadStatus();`
- `public void setReadStatus(com.tridium.modbusCore.client.datatypes.BCommStatus);`
- `public void read();`
- `public void fireReadSuccessful(javax.baja.sys.BValue);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.client.datatypes.BModbusClientStringRecord();`
- `public javax.baja.util.IFuture post(javax.baja.sys.Action, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public void doWrite();`
- `private void writeRecords(com.tridium.modbusCore.client.BModbusClientDevice);`
- `public void doRead();`
- `private void readRecords(com.tridium.modbusCore.client.BModbusClientDevice);`
- `private static byte[] appendBytes(byte[], byte[]);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.BModbusServerDevice`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable getValidCoilsRange();`
- `public void setValidCoilsRange(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable);`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable getValidStatusRange();`
- `public void setValidStatusRange(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable);`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable getValidHoldingRegistersRange();`
- `public void setValidHoldingRegistersRange(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable);`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable getValidInputRegistersRange();`
- `public void setValidInputRegistersRange(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable);`
- `public com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt getPoints();`
- `public void setPoints(com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.BModbusServerDevice();`
- `public void started() throws java.lang.Exception;`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `private javax.baja.nre.util.IntHashMap initCoilMap();`
- `private javax.baja.nre.util.IntHashMap initStatusMap();`
- `private javax.baja.nre.util.IntHashMap initHoldingRegisterMap();`
- `private javax.baja.nre.util.IntHashMap initInputRegisterMap();`
- `public java.lang.String toString(javax.baja.sys.Context);`
- `public void doPing();`
- `public boolean isHoldingRegisterAddressValid(int, int);`
- `public byte[] getHoldingRegisterValues(int, int) throws com.tridium.modbusCore.ModbusException;`
- `public void setHoldingRegisterValues(int, byte[]) throws com.tridium.modbusCore.ModbusException;`
- `public boolean isInputRegisterAddressValid(int, int);`
- `public byte[] getInputRegisterValues(int, int) throws com.tridium.modbusCore.ModbusException;`
- `public void setInputRegisterValues(int, byte[]) throws com.tridium.modbusCore.ModbusException;`
- `public boolean isCoilAddressValid(int, int);`
- `public byte[] getCoilStatusValues(int, int) throws com.tridium.modbusCore.ModbusException;`
- `public void setCoilStatusValue(int, boolean) throws com.tridium.modbusCore.ModbusException;`
- `public void setCoilStatusValue(int, int, byte[]) throws com.tridium.modbusCore.ModbusException;`
- `public boolean isStatusAddressValid(int, int);`
- `public byte[] getInputStatusValues(int, int) throws com.tridium.modbusCore.ModbusException;`
- `public void setInputStatusValue(int, boolean) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] getFileRecordData(int, int, int) throws com.tridium.modbusCore.ModbusException;`
- `public byte[] setFileRecordData(int, int, int, byte[]) throws com.tridium.modbusCore.ModbusException;`
- `private com.tridium.modbusCore.server.datatypes.BModbusServerStringRecord[] getStringFileRecords();`
- `private void getFileRecords(javax.baja.sys.BComponent, javax.baja.sys.Type, java.util.ArrayList);`
- `public javax.baja.driver.point.BPointDeviceExt getPointDeviceExt();`
- `public void spy(javax.baja.spy.SpyWriter) throws java.lang.Exception;`
- `private void writeIntHashMap(javax.baja.spy.SpyWriter, javax.baja.nre.util.IntHashMap);`
- `private void setStatusForDuplicateAddress();`
- `public javax.baja.sys.BIcon getIcon();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.BModbusServerNetwork`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.BModbusServerNetwork();`
- `public void startComm() throws java.lang.Exception;`
- `public void stopComm() throws java.lang.Exception;`
- `protected boolean initializeNetwork();`
- `protected void cleanupNetwork();`
- `protected void startHelpers();`
- `protected void stopHelpers();`
- `public boolean isCommActive();`
- `public void removed(javax.baja.sys.Property, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `private void searchAndDeleteSlaveDevice(javax.baja.sys.BComponent);`
- `private void deleteSlaveDevice(javax.baja.sys.BComponent);`
- `public void removeDeviceAddress(int);`
- `public void addDeviceAddress(int);`
- `public boolean isUniqueDeviceAddress(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest`
- `public com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest(byte[]);`
- `public int getNumSubRequests();`
- `public int getFileNumber(int);`
- `public int getStartingRecordNumber(int);`
- `public int getRecordLength(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.messages.ModbusServerReadFileResponse`
- `public com.tridium.modbusCore.server.messages.ModbusServerReadFileResponse(int, com.tridium.modbusCore.BModbusDevice, com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest);`
- `protected com.tridium.modbusCore.messages.ModbusOutputStream formatBaseMessage() throws java.io.IOException;`
- `public void addSubRequestData(int, int, int, byte[]) throws java.io.IOException;`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.messages.ModbusServerReadRequest`
- `public com.tridium.modbusCore.server.messages.ModbusServerReadRequest(int, com.tridium.modbusCore.BModbusDevice, byte[]);`
- `public void setTransactionIdentifier(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest`
- `public com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest(byte[]);`
- `public int getNumSubRequests();`
- `public int getFileNumber(int);`
- `public int getStartingRecordNumber(int);`
- `public int getRecordLength(int);`
- `public byte[] getRecordData(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.messages.ModbusServerWriteFileResponse`
- `public com.tridium.modbusCore.server.messages.ModbusServerWriteFileResponse(int, com.tridium.modbusCore.BModbusDevice, com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest);`
- `protected com.tridium.modbusCore.messages.ModbusOutputStream formatBaseMessage() throws java.io.IOException;`
- `public void addSubRequestData(int, int, int, byte[]) throws java.io.IOException;`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.messages.ModbusServerWriteReadRequest`
- `public com.tridium.modbusCore.server.messages.ModbusServerWriteReadRequest(int, com.tridium.modbusCore.BModbusDevice, byte[]);`
- `public float getFloat(int, int, boolean);`
- `public int getRegister(int, int, boolean);`
- `public void setTransactionIdentifier(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.messages.ModbusServerWriteRequest`
- `public com.tridium.modbusCore.server.messages.ModbusServerWriteRequest(int, com.tridium.modbusCore.BModbusDevice, byte[]);`
- `public float getFloat(int, int, boolean);`
- `public int getRegister(int, int, boolean);`
- `public void setTransactionIdentifier(int);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.point.BModbusServerBooleanProxyExt`
- `public com.tridium.modbusCore.enums.BStatusTypeEnum getStatusType();`
- `public void setStatusType(com.tridium.modbusCore.enums.BStatusTypeEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.point.BModbusServerBooleanProxyExt();`
- `public void read();`
- `private void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setBinaryOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `protected boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `private boolean isCoilStatusType();`
- `public void doWrite(javax.baja.status.BStatusValue);`
- `private boolean updateOutput(javax.baja.status.BStatusValue);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.point.BModbusServerNumericProxyExt`
- `public com.tridium.modbusCore.enums.BRegisterTypeEnum getRegType();`
- `public void setRegType(com.tridium.modbusCore.enums.BRegisterTypeEnum);`
- `public com.tridium.modbusCore.enums.BDataTypeEnum getDataType();`
- `public void setDataType(com.tridium.modbusCore.enums.BDataTypeEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.point.BModbusServerNumericProxyExt();`
- `public void read();`
- `private void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setIntegerOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `private void setFloatOutValues(com.tridium.modbusCore.messages.ModbusResponse, int);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `protected boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `private boolean isHoldingRegisterType();`
- `private boolean isDataTypeInteger();`
- `public boolean isDataTypeLong();`
- `public boolean isDataTypeSignedLong();`
- `public boolean isDataTypeUnsignedLong();`
- `public boolean isDataTypeFloat();`
- `private boolean isDataTypeSigned();`
- `public void doWrite(javax.baja.status.BStatusValue);`
- `private boolean updateOutput(javax.baja.status.BStatusValue);`
- `private byte[] setIntegerByteArray(double);`
- `private byte[] setLongByteArray(double);`
- `private byte[] setFloatByteArray(double);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt`
- `public com.tridium.modbusCore.server.point.BModbusServerPointDeviceExt();`
- `public javax.baja.sys.Type getType();`
- `public javax.baja.sys.Type getDeviceType();`
- `public javax.baja.sys.Type getProxyExtType();`
- `public javax.baja.sys.Type getPointFolderType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public void childParented(javax.baja.sys.Property, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `private boolean writablePointAlreadyExists(com.tridium.modbusCore.server.point.BModbusServerProxyExt);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.point.BModbusServerPointFolder`
- `public com.tridium.modbusCore.server.point.BModbusServerPointFolder();`
- `public javax.baja.sys.Type getType();`
- `public void childParented(javax.baja.sys.Property, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `private boolean writablePointAlreadyExists(com.tridium.modbusCore.server.point.BModbusServerProxyExt);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.point.BModbusServerProxyExt`
- `public com.tridium.modbusCore.server.point.BModbusServerProxyExt();`
- `public javax.baja.sys.Type getType();`
- `public javax.baja.driver.point.BReadWriteMode getMode();`
- `public javax.baja.sys.Type getDeviceExtType();`
- `public boolean write(javax.baja.sys.Context) throws java.lang.Exception;`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `protected void convertDeviceToProxy(javax.baja.status.BStatusValue, javax.baja.status.BStatusValue);`
- `protected final void checkConfiguration();`
- `protected boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public abstract com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.point.BModbusServerRegisterBitProxyExt`
- `public com.tridium.modbusCore.enums.BRegisterTypeEnum getRegType();`
- `public void setRegType(com.tridium.modbusCore.enums.BRegisterTypeEnum);`
- `public int getBitNumber();`
- `public void setBitNumber(int);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.point.BModbusServerRegisterBitProxyExt();`
- `public void read();`
- `private void setOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `private void setBinaryOutValues(com.tridium.modbusCore.messages.ModbusResponse);`
- `public com.tridium.modbusCore.enums.BRegisterTypesEnum determineRegisterType();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `protected boolean isValidAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `private boolean isHoldingRegisterType();`
- `public void doWrite(javax.baja.status.BStatusValue);`
- `private boolean updateOutput(javax.baja.status.BStatusValue);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry`
- `public boolean getEnabled();`
- `public void setEnabled(boolean);`
- `public boolean getCriticalData();`
- `public void setCriticalData(boolean);`
- `public int getStartingAddressOffset();`
- `public void setStartingAddressOffset(int);`
- `public int getSize();`
- `public void setSize(int);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry();`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry(boolean, int, int);`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry);`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public java.lang.String toString(javax.baja.sys.Context);`
- `public java.lang.String toDebugString();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public boolean containsAddress(int);`
- `public byte[] getPersistedData();`
- `public void setPersistedData(javax.baja.nre.util.IntHashMap, boolean);`
- `public void setPersistedData(byte[]);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable`
- `public void addRange(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry);`
- `public void clear();`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable();`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry, java.lang.String);`
- `public com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeTable(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry[]);`
- `public synchronized com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry[] getModbusRegisterRangeList();`
- `public synchronized com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry[] getEnabledModbusRegisterRangeList();`
- `public void addEntry(java.lang.String, com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry);`
- `public void clearEntries();`
- `public void setModbusRegisterRangeList(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry[]);`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void removed(javax.baja.sys.Property, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public void added(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public void doAddRange(com.tridium.modbusCore.server.datatypes.BModbusRegisterRangeEntry);`
- `public void doClear();`
- `public boolean containsAddress(int);`
- `public java.lang.Integer[] getValidAddressArray();`
- `private static boolean addressExists(java.lang.Integer[], int);`
- `public void setPersistedData(javax.baja.nre.util.IntHashMap, boolean);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.datatypes.BModbusServerStringRecord`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.server.datatypes.BModbusServerStringRecord();`
- `public void doWrite();`
- `public byte[] setBytes(byte[], int, int) throws com.tridium.modbusCore.ModbusException;`
- `public boolean containsRecords(int, int);`
- `public byte[] getBytes(int, int) throws com.tridium.modbusCore.ModbusException;`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.util.TLinkedListElement`
- `public abstract com.tridium.modbusCore.server.util.TLinkedListElement getNext();`
- `public abstract void setNext(com.tridium.modbusCore.server.util.TLinkedListElement);`
- `public abstract com.tridium.modbusCore.server.util.TLinkedListManager getLinkedListManager();`
- `public abstract void setLinkedListManager(com.tridium.modbusCore.server.util.TLinkedListManager);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.util.TLinkedListManager$Enumerator`
- `public com.tridium.modbusCore.server.util.TLinkedListManager$Enumerator(com.tridium.modbusCore.server.util.TLinkedListManager);`
- `public boolean hasMoreElements();`
- `public java.lang.Object nextElement();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.server.util.TLinkedListManager`
- `public com.tridium.modbusCore.server.util.TLinkedListManager(java.lang.String);`
- `public synchronized int size();`
- `public synchronized boolean isEmpty();`
- `public synchronized void signal();`
- `public synchronized void addToHead(com.tridium.modbusCore.server.util.TLinkedListElement);`
- `public synchronized void addToTail(com.tridium.modbusCore.server.util.TLinkedListElement);`
- `public synchronized com.tridium.modbusCore.server.util.TLinkedListElement removeFromHead();`
- `public synchronized com.tridium.modbusCore.server.util.TLinkedListElement removeFromHead(long) throws java.lang.InterruptedException;`
- `public java.lang.String getName();`
- `public java.lang.String toString();`
- `public java.util.Enumeration elements();`
- `static com.tridium.modbusCore.server.util.TLinkedListElement access$000(com.tridium.modbusCore.server.util.TLinkedListManager);`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.datatypes.BFlexAddress`
- `public com.tridium.modbusCore.enums.BAddressFormatEnum getAddressFormat();`
- `public void setAddressFormat(com.tridium.modbusCore.enums.BAddressFormatEnum);`
- `public java.lang.String getAddress();`
- `public void setAddress(java.lang.String);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.datatypes.BFlexAddress();`
- `public com.tridium.modbusCore.datatypes.BFlexAddress(com.tridium.modbusCore.enums.BAddressFormatEnum, java.lang.String);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress(java.lang.String);`
- `public com.tridium.modbusCore.datatypes.BFlexAddress(com.tridium.modbusCore.datatypes.BFlexAddress);`
- `public boolean isHexFormat();`
- `public boolean isDecimalFormat();`
- `public boolean isModbusFormat();`
- `public boolean isValid();`
- `public boolean isModbusAnalogAddress();`
- `public boolean isModbusDigitalAddress();`
- `public boolean isModbusHoldingAddress();`
- `public boolean isModbusInputAddress();`
- `public boolean isModbusCoilAddress();`
- `public boolean isModbusStatusAddress();`
- `public java.lang.String getFlexAddress();`
- `public int getDataAddress();`
- `public int getDataAddressNoModbusAltering();`
- `public void setAddressFromInt(int);`
- `public void setAddressFromString(java.lang.String);`
- `public java.lang.String toString(javax.baja.sys.Context);`
- `public java.lang.String toDebugString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.datatypes.BModbusConfig`
- `public boolean getOverrideNetwork();`
- `public void setOverrideNetwork(boolean);`
- `public com.tridium.modbusCore.enums.BDataByteOrderEnum getFloatByteOrder();`
- `public void setFloatByteOrder(com.tridium.modbusCore.enums.BDataByteOrderEnum);`
- `public com.tridium.modbusCore.enums.BDataByteOrderEnum getLongByteOrder();`
- `public void setLongByteOrder(com.tridium.modbusCore.enums.BDataByteOrderEnum);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.datatypes.BModbusConfig();`
- `public com.tridium.modbusCore.datatypes.BModbusConfig(com.tridium.modbusCore.datatypes.BModbusConfig);`
- `public java.lang.String toString(javax.baja.sys.Context);`
- `public java.lang.String toDebugString();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.datatypes.BModbusFileRecord`
- `public com.tridium.modbusCore.datatypes.BModbusFileRecord();`
- `public javax.baja.sys.BBlob getData();`
- `public void setData(javax.baja.sys.BBlob);`
- `public int getFileNumber();`
- `public void setFileNumber(int);`
- `public int getStartingRecordNumber();`
- `public void setStartingRecordNumber(int);`
- `public int getRecordLength();`
- `public void setRecordLength(int);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.BModbusDevice getDevice();`
- `public com.tridium.modbusCore.BModbusNetwork getNetwork();`

## `modbusCore-rt.jar` — `com.tridium.modbusCore.datatypes.BModbusStringRecord`
- `public boolean getWriteOnInputChange();`
- `public void setWriteOnInputChange(boolean);`
- `public boolean getPadding();`
- `public void setPadding(boolean);`
- `public java.lang.String getInput();`
- `public void setInput(java.lang.String);`
- `public java.lang.String getOutput();`
- `public void setOutput(java.lang.String);`
- `public void write();`
- `public void fireWriteSuccessful(javax.baja.sys.BValue);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.datatypes.BModbusStringRecord();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public javax.baja.util.IFuture post(javax.baja.sys.Action, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public abstract void doWrite();`
- `protected void setOutputBytes(byte[]);`
- `protected byte[] getInputBytes(int, java.lang.String);`
- `protected static byte[] getStringBytes(java.lang.String, int, java.lang.String);`
- `protected static byte[] padBytes(byte[], int, java.lang.String);`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BFlexAddressFE`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusCore.ui.BFlexAddressFE();`
- `protected void doSetReadonly(boolean);`
- `protected void doLoadValue(javax.baja.sys.BObject, javax.baja.sys.Context) throws java.lang.Exception;`
- `protected javax.baja.sys.BObject doSaveValue(javax.baja.sys.BObject, javax.baja.sys.Context) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusController`
- `public com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusController(com.tridium.modbusCore.ui.BModbusDeviceManager, javax.baja.driver.ui.device.BDeviceManager);`
- `public javax.baja.workbench.mgr.MgrEdit promptForNew(javax.baja.sys.Context) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusModel`
- `public com.tridium.modbusCore.ui.BModbusDeviceManager$ModbusModel(com.tridium.modbusCore.ui.BModbusDeviceManager, com.tridium.modbusCore.ui.BModbusDeviceManager);`
- `public javax.baja.workbench.mgr.MgrTypeInfo[] getNewTypes();`
- `public javax.baja.sys.BComponent newInstance(javax.baja.workbench.mgr.MgrTypeInfo, int) throws java.lang.Exception;`
- `public javax.baja.workbench.mgr.MgrColumn[] makeColumns();`
- `public void addDefaultModbusColumns(java.util.List);`
- `public void addCustomModbusColumns(java.util.List);`
- `protected com.tridium.modbusCore.BModbusDevice getModbusDeviceInstance();`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusDeviceManager`
- `public com.tridium.modbusCore.ui.BModbusDeviceManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.workbench.mgr.MgrModel makeModel();`
- `protected javax.baja.workbench.mgr.MgrController makeController();`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusAbsAddress`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusAbsAddress();`
- `public java.lang.Object get(java.lang.Object);`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBeginningBit`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusBeginningBit();`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`
- `public void save(javax.baja.workbench.mgr.MgrEditRow, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public java.lang.String toDisplayString(java.lang.Object, java.lang.Object, javax.baja.sys.Context);`
- `public javax.baja.workbench.BWbEditor toEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor);`
- `public void fromEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusBitNumber`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusBitNumber();`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`
- `public void save(javax.baja.workbench.mgr.MgrEditRow, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public java.lang.String toDisplayString(java.lang.Object, java.lang.Object, javax.baja.sys.Context);`
- `public javax.baja.workbench.BWbEditor toEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor);`
- `public void fromEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataSource`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataSource();`
- `public java.lang.Object get(java.lang.Object);`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataType`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusDataType();`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`
- `public void save(javax.baja.workbench.mgr.MgrEditRow, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public java.lang.String toDisplayString(java.lang.Object, java.lang.Object, javax.baja.sys.Context);`
- `public javax.baja.workbench.BWbEditor toEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor);`
- `public void fromEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumRegisters`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumRegisters();`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`
- `public void save(javax.baja.workbench.mgr.MgrEditRow, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public java.lang.String toDisplayString(java.lang.Object, java.lang.Object, javax.baja.sys.Context);`
- `public javax.baja.workbench.BWbEditor toEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor);`
- `public void fromEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumberOfBits`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusNumberOfBits();`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`
- `public void save(javax.baja.workbench.mgr.MgrEditRow, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public java.lang.String toDisplayString(java.lang.Object, java.lang.Object, javax.baja.sys.Context);`
- `public javax.baja.workbench.BWbEditor toEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor);`
- `public void fromEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointController`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointController(com.tridium.modbusCore.ui.BModbusPointManager, javax.baja.driver.ui.point.BPointManager);`
- `public javax.baja.workbench.mgr.MgrEdit promptForNew(javax.baja.sys.Context) throws java.lang.Exception;`
- `private boolean validAddress(javax.baja.workbench.mgr.MgrTypeInfo, com.tridium.modbusCore.datatypes.BFlexAddress);`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointModel`
- `com.tridium.modbusCore.ui.BModbusPointManager$ModbusPointModel(com.tridium.modbusCore.ui.BModbusPointManager, com.tridium.modbusCore.ui.BModbusPointManager);`
- `protected javax.baja.workbench.mgr.MgrColumn[] makeColumns();`
- `public javax.baja.workbench.mgr.MgrTypeInfo[] getNewTypes();`
- `public void addEnumBitsPointTypes(java.util.List, boolean);`
- `public void addNumericBitsPointTypes(java.util.List, boolean);`
- `public void addRegisterBitPointTypes(java.util.List, boolean);`
- `public javax.baja.sys.BComponent newInstance(javax.baja.workbench.mgr.MgrTypeInfo) throws java.lang.Exception;`
- `public javax.baja.sys.BComponent newInstance(javax.baja.workbench.mgr.MgrTypeInfo, com.tridium.modbusCore.datatypes.BFlexAddress, int, com.tridium.modbusCore.enums.BDataTypeEnum) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusRegType`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusRegType();`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`
- `public void save(javax.baja.workbench.mgr.MgrEditRow, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public java.lang.String toDisplayString(java.lang.Object, java.lang.Object, javax.baja.sys.Context);`
- `public javax.baja.workbench.BWbEditor toEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor);`
- `public void fromEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusStatusType`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusStatusType();`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`
- `public void save(javax.baja.workbench.mgr.MgrEditRow, javax.baja.sys.BValue, javax.baja.sys.Context);`
- `public java.lang.String toDisplayString(java.lang.Object, java.lang.Object, javax.baja.sys.Context);`
- `public javax.baja.workbench.BWbEditor toEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor);`
- `public void fromEditor(javax.baja.workbench.mgr.MgrEditRow[], int, javax.baja.workbench.BWbEditor) throws java.lang.Exception;`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager$ModbusType`
- `public com.tridium.modbusCore.ui.BModbusPointManager$ModbusType(int);`
- `public java.lang.Object get(java.lang.Object);`
- `public javax.baja.sys.BValue load(javax.baja.workbench.mgr.MgrEditRow);`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.ui.BModbusPointManager`
- `public com.tridium.modbusCore.ui.BModbusPointManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.workbench.mgr.MgrModel makeModel();`
- `protected javax.baja.workbench.mgr.MgrController makeController();`
- `protected boolean isModbusSlave();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusRegisterBitExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusBooleanExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusEnumBitsExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusNumericExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusNumericBitsExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusStringExt();`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.client.ui.BModbusClientPointManager`
- `public com.tridium.modbusCore.client.ui.BModbusClientPointManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusRegisterBitExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusBooleanExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusEnumBitsExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusNumericExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusNumericBitsExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusStringExt();`

## `modbusCore-wb.jar` — `com.tridium.modbusCore.server.ui.BModbusServerPointManager`
- `public com.tridium.modbusCore.server.ui.BModbusServerPointManager();`
- `public javax.baja.sys.Type getType();`
- `protected boolean isModbusSlave();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusRegisterBitExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusBooleanExt();`
- `protected javax.baja.control.ext.BAbstractProxyExt makeModbusNumericExt();`

## `modbusSlave-rt.jar` — `com.tridium.modbusSlave.BModbusSlaveDevice`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusSlave.BModbusSlaveDevice();`
- `public javax.baja.sys.Type getNetworkType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public int getModbusMode();`

## `modbusSlave-rt.jar` — `com.tridium.modbusSlave.BModbusSlaveDeviceFolder`
- `public com.tridium.modbusSlave.BModbusSlaveDeviceFolder();`
- `public javax.baja.sys.Type getType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`

## `modbusSlave-rt.jar` — `com.tridium.modbusSlave.BModbusSlaveNetwork`
- `public javax.baja.sys.BRelTime getInterMessageDelay();`
- `public void setInterMessageDelay(javax.baja.sys.BRelTime);`
- `public javax.baja.serial.BSerialHelper getSerialPortConfig();`
- `public void setSerialPortConfig(javax.baja.serial.BSerialHelper);`
- `public com.tridium.modbusCore.enums.BModbusDataModeEnum getModbusDataMode();`
- `public void setModbusDataMode(com.tridium.modbusCore.enums.BModbusDataModeEnum);`
- `public boolean getSnifferMode();`
- `public void setSnifferMode(boolean);`
- `public javax.baja.sys.Type getType();`
- `public javax.baja.sys.Type getDeviceType();`
- `public javax.baja.sys.Type getDeviceFolderType();`
- `public final javax.baja.license.Feature getLicenseFeature();`
- `public com.tridium.modbusSlave.BModbusSlaveNetwork();`
- `public int getModbusMode();`
- `public void serviceStarted() throws java.lang.Exception;`
- `public void startComm() throws java.lang.Exception;`
- `public javax.baja.log.Log getLog();`
- `protected com.tridium.basicdriver.comm.Comm makeComm();`
- `protected void initComm(com.tridium.basicdriver.comm.Comm);`
- `public void reopenPort();`
- `private void restartSerialNetwork() throws java.lang.Exception;`
- `public void atSteadyState();`
- `protected boolean initializeNetwork();`
- `protected void startHelpers();`
- `protected void stopHelpers();`
- `public com.tridium.modbusSlave.comm.ModbusUnsolicitedReceive unsolicitedReceive();`
- `protected void processNameSubscriberEvent(javax.baja.sys.BComponentEvent);`
- `public com.tridium.modbusSlave.BModbusSlaveDevice findModbusDevice(int);`

## `modbusSlave-rt.jar` — `com.tridium.modbusSlave.comm.ModbusSlaveRxDriver`
- `public com.tridium.modbusSlave.comm.ModbusSlaveRxDriver(com.tridium.modbusSlave.BModbusSlaveNetwork);`
- `public void setAlive(boolean);`
- `public boolean isAlive();`
- `public void run();`
- `private void processRTUCharacter(int);`
- `private void processASCIICharacter(int);`
- `protected void messageComplete();`
- `protected com.tridium.basicdriver.message.ReceivedMessage receive() throws java.lang.Exception;`
- `private void logTrace(java.lang.String);`
- `protected boolean isAsciiProtocol();`

## `modbusSlave-rt.jar` — `com.tridium.modbusSlave.comm.ModbusSlaveSerialComm`
- `public com.tridium.modbusSlave.comm.ModbusSlaveSerialComm(com.tridium.modbusSlave.BModbusSlaveNetwork);`
- `protected boolean started() throws java.lang.Exception;`
- `protected void stopped() throws java.lang.Exception;`
- `public com.tridium.basicdriver.message.Message transmit(com.tridium.basicdriver.message.Message, javax.baja.sys.BRelTime, int) throws com.tridium.basicdriver.util.BasicException;`
- `public void transmitNoResponse(com.tridium.basicdriver.message.Message) throws com.tridium.basicdriver.util.BasicException;`
- `public void receive(com.tridium.basicdriver.message.ReceivedMessage);`
- `protected void performInterMessageDelay();`
- `protected void setReceivedMessageTicks(long);`
- `public javax.baja.serial.BISerialPort getSerialPort();`

## `modbusSlave-rt.jar` — `com.tridium.modbusSlave.comm.ModbusUnsolicitedReceive`
- `public com.tridium.modbusSlave.comm.ModbusUnsolicitedReceive(com.tridium.modbusSlave.BModbusSlaveNetwork);`
- `public final void init();`
- `public final void cleanup();`
- `public final void start();`
- `public final void stop();`
- `public boolean isDying();`
- `public void atSteadyState();`
- `public void run();`
- `private void processReadRequest(com.tridium.modbusSlave.BModbusSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerReadRequest);`
- `private void processWriteRequest(com.tridium.modbusSlave.BModbusSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerWriteRequest);`
- `private void processReadFileRequest(com.tridium.modbusSlave.BModbusSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest);`
- `private void processWriteFileRequest(com.tridium.modbusSlave.BModbusSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest);`
- `public void receiveMessage(com.tridium.modbusSlave.comm.UnsolicitedMessageElement);`
- `public com.tridium.modbusSlave.BModbusSlaveDevice findModbusDevice(int);`

## `modbusSlave-rt.jar` — `com.tridium.modbusSlave.comm.UnsolicitedMessageElement`
- `public com.tridium.modbusSlave.comm.UnsolicitedMessageElement(byte[]);`
- `public com.tridium.modbusCore.server.util.TLinkedListElement getNext();`
- `public void setNext(com.tridium.modbusCore.server.util.TLinkedListElement);`
- `public com.tridium.modbusCore.server.util.TLinkedListManager getLinkedListManager();`
- `public void setLinkedListManager(com.tridium.modbusCore.server.util.TLinkedListManager);`
- `public byte[] getMessage();`
- `public void setMessage(byte[]);`
- `public java.lang.String toString();`

## `modbusSlave-wb.jar` — `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager$ModbusSlaveModel`
- `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager$ModbusSlaveModel(com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager, com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager);`
- `public javax.baja.workbench.mgr.MgrTypeInfo[] getNewTypes();`
- `protected com.tridium.modbusCore.BModbusDevice getModbusDeviceInstance();`

## `modbusSlave-wb.jar` — `com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager`
- `public com.tridium.modbusSlave.ui.BModbusSlaveDeviceManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.workbench.mgr.MgrModel makeModel();`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.BModbusTcpDevice`
- `public java.lang.String getIpAddress();`
- `public void setIpAddress(java.lang.String);`
- `public int getPort();`
- `public void setPort(int);`
- `public com.tridium.modbusTcp.BSocketStatusEnum getSocketStatus();`
- `public void setSocketStatus(com.tridium.modbusTcp.BSocketStatusEnum);`
- `public boolean getDisableTransactionIdCheck();`
- `public void setDisableTransactionIdCheck(boolean);`
- `public int getMaxTransactionId();`
- `public void setMaxTransactionId(int);`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusTcp.BModbusTcpDevice();`
- `public javax.baja.sys.Type getNetworkType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public void started() throws java.lang.Exception;`
- `public void stationStarted();`
- `public void startComm();`
- `public void stopped() throws java.lang.Exception;`
- `public void stopComm();`
- `public int getModbusMode();`
- `public java.net.InetAddress getInetAddr();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public com.tridium.basicdriver.message.Message sendModbusMessage(com.tridium.basicdriver.message.Message);`
- `public com.tridium.modbusTcp.comm.ModbusTcpComm getComm();`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.BModbusTcpDeviceFolder`
- `public com.tridium.modbusTcp.BModbusTcpDeviceFolder();`
- `public javax.baja.sys.Type getType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.BModbusTcpGateway`
- `public java.lang.String getIpAddress();`
- `public void setIpAddress(java.lang.String);`
- `public int getPort();`
- `public void setPort(int);`
- `public com.tridium.modbusTcp.BSocketStatusEnum getSocketStatus();`
- `public void setSocketStatus(com.tridium.modbusTcp.BSocketStatusEnum);`
- `public javax.baja.sys.Type getType();`
- `public javax.baja.sys.Type getDeviceType();`
- `public javax.baja.sys.Type getDeviceFolderType();`
- `public com.tridium.modbusTcp.BModbusTcpGateway();`
- `protected com.tridium.basicdriver.comm.Comm makeComm();`
- `protected boolean initializeNetwork();`
- `public boolean isCommActive();`
- `public java.net.InetAddress getInetAddr();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public com.tridium.basicdriver.message.Message sendSync(com.tridium.basicdriver.message.Message, javax.baja.sys.BRelTime, int);`
- `public javax.baja.agent.AgentList getAgents(javax.baja.sys.Context);`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.BModbusTcpGatewayDevice`
- `public javax.baja.sys.Type getType();`
- `public com.tridium.modbusTcp.BModbusTcpGatewayDevice();`
- `public javax.baja.sys.Type getNetworkType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`
- `public int getModbusMode();`
- `public com.tridium.basicdriver.message.Message sendModbusMessage(com.tridium.basicdriver.message.Message);`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.BModbusTcpGatewayDeviceFolder`
- `public com.tridium.modbusTcp.BModbusTcpGatewayDeviceFolder();`
- `public javax.baja.sys.Type getType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.BModbusTcpNetwork`
- `public javax.baja.sys.BRelTime getSocketOptionTimeout();`
- `public void setSocketOptionTimeout(javax.baja.sys.BRelTime);`
- `public javax.baja.sys.Type getType();`
- `public javax.baja.sys.Type getDeviceType();`
- `public javax.baja.sys.Type getDeviceFolderType();`
- `public final javax.baja.license.Feature getLicenseFeature();`
- `public com.tridium.modbusTcp.BModbusTcpNetwork();`
- `public int getModbusMode();`
- `protected com.tridium.basicdriver.comm.Comm makeComm();`
- `public void startComm() throws java.lang.Exception;`
- `public void stopComm() throws java.lang.Exception;`
- `protected boolean initializeNetwork();`
- `public boolean isCommActive();`
- `public javax.baja.log.Log getLog();`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.BSocketStatusEnum`
- `public javax.baja.sys.Type getType();`
- `public static com.tridium.modbusTcp.BSocketStatusEnum make(int);`
- `public static com.tridium.modbusTcp.BSocketStatusEnum make(java.lang.String);`
- `private com.tridium.modbusTcp.BSocketStatusEnum(int);`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.comm.ModbusTcpComm`
- `public com.tridium.modbusTcp.comm.ModbusTcpComm(com.tridium.modbusCore.BModbusNetwork);`
- `protected boolean started() throws java.lang.Exception;`
- `protected void stopped() throws java.lang.Exception;`
- `public void setDevice(com.tridium.modbusCore.BModbusDevice);`
- `public com.tridium.modbusCore.BModbusDevice getDevice();`
- `public java.lang.String devName();`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.comm.ModbusTcpRxDriver`
- `public com.tridium.modbusTcp.comm.ModbusTcpRxDriver(com.tridium.modbusCore.BModbusNetwork);`
- `public void startSocketManager();`
- `public void writeOutputStream(com.tridium.basicdriver.message.Message) throws java.lang.Exception;`
- `protected com.tridium.basicdriver.message.ReceivedMessage receive() throws java.lang.Exception;`
- `private boolean isConnected();`
- `protected synchronized void switchState(int);`
- `public void stopSocketManager();`
- `private boolean finiteStateMachine();`
- `private boolean readMessage();`
- `protected boolean readMessageFromStream();`
- `protected void setSocketTimeout();`
- `public void closeSocket();`
- `private void failureSocketConnectionInit(java.lang.Exception);`
- `private void notifyConnectMonitor();`
- `private void successSocketConnectionInit();`
- `private void connectSocket() throws java.lang.Exception;`
- `public void nullStreams();`
- `private void createStreams() throws java.io.IOException;`
- `public synchronized void initSocketConnection();`
- `protected void detailsLn(java.lang.String);`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.comm.ModbusTcpSendRequest`
- `public com.tridium.modbusTcp.comm.ModbusTcpSendRequest();`
- `public com.tridium.modbusTcp.comm.ModbusTcpSendRequest(com.tridium.modbusTcp.BModbusTcpDevice, com.tridium.basicdriver.message.Message, boolean);`
- `public java.lang.String toString();`
- `public void run();`
- `public synchronized void execute();`
- `public synchronized com.tridium.basicdriver.message.Message getResponse(int);`

## `modbusTcp-rt.jar` — `com.tridium.modbusTcp.comm.ModbusTcpTxDriver`
- `public com.tridium.modbusTcp.comm.ModbusTcpTxDriver();`
- `public void writeMessage(com.tridium.basicdriver.message.Message);`

## `modbusTcp-wb.jar` — `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager$ModbusTcpModel`
- `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager$ModbusTcpModel(com.tridium.modbusTcp.ui.BModbusTcpDeviceManager, com.tridium.modbusTcp.ui.BModbusTcpDeviceManager);`
- `public javax.baja.workbench.mgr.MgrTypeInfo[] getNewTypes();`
- `protected void addCustomModbusTcpColumns(java.util.List);`
- `protected com.tridium.modbusCore.BModbusDevice getModbusDeviceInstance();`

## `modbusTcp-wb.jar` — `com.tridium.modbusTcp.ui.BModbusTcpDeviceManager`
- `public com.tridium.modbusTcp.ui.BModbusTcpDeviceManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.workbench.mgr.MgrModel makeModel();`

## `modbusTcp-wb.jar` — `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager$ModbusTcpGatewayModel`
- `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager$ModbusTcpGatewayModel(com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager, com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager);`
- `public javax.baja.workbench.mgr.MgrTypeInfo[] getNewTypes();`
- `public void addCustomModbusColumns(java.util.List);`
- `protected void addCustomModbusTcpColumns(java.util.List);`
- `protected com.tridium.modbusCore.BModbusDevice getModbusDeviceInstance();`

## `modbusTcp-wb.jar` — `com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager`
- `public com.tridium.modbusTcp.ui.BModbusTcpGatewayDeviceManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.workbench.mgr.MgrModel makeModel();`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice`
- `public javax.baja.sys.Type getType();`
- `public int getModbusMode();`
- `public com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice();`
- `public javax.baja.sys.Type getNetworkType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.BModbusTcpSlaveDeviceFolder`
- `public com.tridium.modbusTcpSlave.BModbusTcpSlaveDeviceFolder();`
- `public javax.baja.sys.Type getType();`
- `public boolean isParentLegal(javax.baja.sys.BComponent);`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork`
- `public javax.baja.firewall.BServerPort getPort();`
- `public void setPort(javax.baja.firewall.BServerPort);`
- `public int getSocketTimeoutInMillis();`
- `public void setSocketTimeoutInMillis(int);`
- `public int getMaximumConnections();`
- `public void setMaximumConnections(int);`
- `public int getCurrentConnections();`
- `public void setCurrentConnections(int);`
- `public javax.baja.sys.Type getType();`
- `public javax.baja.sys.Type getDeviceType();`
- `public javax.baja.sys.Type getDeviceFolderType();`
- `public final javax.baja.license.Feature getLicenseFeature();`
- `public com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork();`
- `public int getModbusMode();`
- `public void serviceStarted() throws java.lang.Exception;`
- `private void buildComm();`
- `public void startComm() throws java.lang.Exception;`
- `public void stopComm() throws java.lang.Exception;`
- `protected com.tridium.basicdriver.comm.Comm makeComm();`
- `public void atSteadyState();`
- `protected boolean initializeNetwork();`
- `protected void startHelpers();`
- `protected void stopHelpers();`
- `public boolean isCommActive();`
- `public javax.baja.log.Log getLog();`
- `public void changed(javax.baja.sys.Property, javax.baja.sys.Context);`
- `public com.tridium.modbusTcpSlave.comm.ModbusUnsolicitedReceive unsolicitedReceive();`
- `public com.tridium.modbusTcpSlave.comm.ModbusTcpServer tcpServer();`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.comm.ModbusTcpServer`
- `public com.tridium.modbusTcpSlave.comm.ModbusTcpServer(com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork);`
- `public void start();`
- `public void stop();`
- `public void run();`
- `private void openPort();`
- `private void acceptSessions();`
- `public void closeConnection(int);`
- `private int addSession(com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession, java.net.Socket);`
- `private void removeSession(int);`
- `private int getNumberSessions();`
- `private void stopSessions();`
- `public void tcpServerDump();`
- `public void removeOldSessions(int);`
- `public boolean isStarted();`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession$ReceiveDriver`
- `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession$ReceiveDriver(com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession, com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession);`
- `public void initModbusnMode();`
- `public void run();`
- `private void messageComplete(byte[], int);`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession`
- `public com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession(java.net.Socket, com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork);`
- `public boolean start();`
- `public synchronized void stop();`
- `public void setSessionId(int);`
- `public synchronized void sendMessage(com.tridium.modbusCore.messages.ModbusMessage);`
- `private void output(com.tridium.modbusCore.messages.ModbusMessage);`
- `static boolean access$000(com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession);`
- `static java.io.InputStream access$100(com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession);`
- `static com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork access$200(com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession);`
- `static boolean access$002(com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession, boolean);`
- `static int access$300(com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession);`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.comm.ModbusUnsolicitedReceive`
- `public com.tridium.modbusTcpSlave.comm.ModbusUnsolicitedReceive(com.tridium.modbusTcpSlave.BModbusTcpSlaveNetwork);`
- `public final void init();`
- `public final void cleanup();`
- `public final void start();`
- `public final void stop();`
- `public boolean isDying();`
- `public void atSteadyState();`
- `public void run();`
- `private com.tridium.modbusCore.messages.ModbusResponse processReadRequest(com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerReadRequest);`
- `private com.tridium.modbusCore.messages.ModbusResponse processWriteRequest(com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerWriteRequest);`
- `private com.tridium.modbusCore.messages.ModbusResponse processReadFileRequest(com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerReadFileRequest, int);`
- `private com.tridium.modbusCore.messages.ModbusResponse processWriteFileRequest(com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice, com.tridium.modbusCore.server.messages.ModbusServerWriteFileRequest, int);`
- `public void receiveMessage(com.tridium.modbusTcpSlave.comm.UnsolicitedMessageElement);`
- `public com.tridium.modbusTcpSlave.BModbusTcpSlaveDevice findModbusDevice(int);`

## `modbusTcpSlave-rt.jar` — `com.tridium.modbusTcpSlave.comm.UnsolicitedMessageElement`
- `public com.tridium.modbusTcpSlave.comm.UnsolicitedMessageElement(byte[], com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession, int);`
- `public com.tridium.modbusCore.server.util.TLinkedListElement getNext();`
- `public void setNext(com.tridium.modbusCore.server.util.TLinkedListElement);`
- `public com.tridium.modbusCore.server.util.TLinkedListManager getLinkedListManager();`
- `public void setLinkedListManager(com.tridium.modbusCore.server.util.TLinkedListManager);`
- `public byte[] getMessage();`
- `public void setMessage(byte[]);`
- `public com.tridium.modbusTcpSlave.comm.ModbusTcpSlaveSession getTcpSession();`
- `public int getTransactionIdentifier();`
- `public java.lang.String toString();`

## `modbusTcpSlave-wb.jar` — `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager$ModbusTcpSlaveModel`
- `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager$ModbusTcpSlaveModel(com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager, com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager);`
- `public javax.baja.workbench.mgr.MgrTypeInfo[] getNewTypes();`
- `protected com.tridium.modbusCore.BModbusDevice getModbusDeviceInstance();`

## `modbusTcpSlave-wb.jar` — `com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager`
- `public com.tridium.modbusTcpSlave.ui.BModbusTcpSlaveDeviceManager();`
- `public javax.baja.sys.Type getType();`
- `protected javax.baja.workbench.mgr.MgrModel makeModel();`

## `modbusTcpSlaveMigrator-wb.jar` — `com.tridium.modbusTcpSlaveMigrator.BModbusTcpSlaveConverter`
- `public com.tridium.modbusTcpSlaveMigrator.BModbusTcpSlaveConverter();`
- `public javax.baja.sys.Type getType();`
- `public java.util.List<java.lang.String> getConvertTypes();`
- `public javax.baja.xml.XElem convertXElem(javax.baja.xml.XElem, java.lang.String, javax.baja.util.Version) throws java.lang.Exception;`
- `public void convertComplex(javax.baja.sys.BComponent, javax.baja.io.ValueDocDecoder$ITypeResolver, javax.baja.sys.BComplex, javax.baja.util.Version);`