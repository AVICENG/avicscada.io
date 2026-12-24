if(NOT DEFINED bacnet_stack_SOURCE_DIR OR
   NOT EXISTS "\${bacnet_stack_SOURCE_DIR}/src/bacnet/datalink/datalink.c")
  message(FATAL_ERROR "Pinned BACnet Stack source is unavailable for AVIC Network Layer send hook")
endif()

set(_avic_datalink "\${bacnet_stack_SOURCE_DIR}/src/bacnet/datalink/datalink.c")
file(READ "\${_avic_datalink}" _avic_datalink_content)
if(NOT _avic_datalink_content MATCHES "AVIC_NETWORK_LAYER_SEND_CALLBACK")
  string(REPLACE
    "#include \"bacnet/bacstr.h\""
    "#include \"bacnet/bacstr.h\"\\n#include \"bacnet/npdu.h\"\\n\\n/* AVIC_NETWORK_LAYER_SEND_CALLBACK: route Station-originated APDUs over the shared BACnet Network. */\\nstatic int (*Avic_Network_Layer_Send_Callback)(BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned);\\nvoid datalink_set_send_callback(int (*callback)(BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned))\\n{\\n    Avic_Network_Layer_Send_Callback = callback;\\n}"
    _avic_datalink_content "\${_avic_datalink_content}")
  set(_avic_send_anchor "    int bytes = 0;\\n\\n    switch (Datalink_Transport) {")
  set(_avic_send_replacement "    int bytes = 0;\\n\\n    if (Avic_Network_Layer_Send_Callback != NULL) {\\n        return Avic_Network_Layer_Send_Callback(dest, npdu_data, pdu, pdu_len);\\n    }\\n    switch (Datalink_Transport) {")
  string(FIND "\${_avic_datalink_content}" "\${_avic_send_anchor}" _avic_send_position)
  if(_avic_send_position EQUAL -1)
    message(FATAL_ERROR "AVIC Network Layer send hook anchor not found in datalink.c")
  endif()
  string(REPLACE "\${_avic_send_anchor}" "\${_avic_send_replacement}"
    _avic_datalink_content "\${_avic_datalink_content}")
  if(NOT _avic_datalink_content MATCHES "AVIC_NETWORK_LAYER_SEND_CALLBACK")
    message(FATAL_ERROR "AVIC Network Layer send hook did not apply")
  endif()
  file(WRITE "\${_avic_datalink}" "\${_avic_datalink_content}")
endif()
