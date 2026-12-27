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