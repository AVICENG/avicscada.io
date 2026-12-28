if(NOT DEFINED bacnet_stack_SOURCE_DIR OR
   NOT EXISTS "${bacnet_stack_SOURCE_DIR}/src/bacnet/datalink/datalink.c")
  message(FATAL_ERROR "Pinned BACnet Stack source is unavailable for AVIC Network Layer send hook")
endif()

set(_avic_datalink "${bacnet_stack_SOURCE_DIR}/src/bacnet/datalink/datalink.c")
file(READ "${_avic_datalink}" _avic_datalink_content)
if(NOT _avic_datalink_content MATCHES "AVIC_NETWORK_LAYER_SEND_CALLBACK")
  set(_avic_include_anchor [=[#include "bacnet/bacstr.h"]=])
  set(_avic_include_replacement [=[#include "bacnet/bacstr.h"
#include "bacnet/bacaddr.h"
#include "bacnet/npdu.h"

/* AVIC_NETWORK_LAYER_SEND_CALLBACK: route Station-originated APDUs over the shared BACnet Network. */
static int (*Avic_Network_Layer_Send_Callback)(BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned);
void datalink_set_send_callback(int (*callback)(BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned))
{
    Avic_Network_Layer_Send_Callback = callback;
}]=])
  string(REPLACE "${_avic_include_anchor}" "${_avic_include_replacement}"
    _avic_datalink_content "${_avic_datalink_content}")
  set(_avic_send_anchor [=[    int bytes = 0;

    switch (Datalink_Transport) {]=])
  set(_avic_send_replacement [=[    int bytes = 0;

    if (Avic_Network_Layer_Send_Callback != NULL) {
        return Avic_Network_Layer_Send_Callback(dest, npdu_data, pdu, pdu_len);
    }
    switch (Datalink_Transport) {]=])
  string(FIND "${_avic_datalink_content}" "${_avic_send_anchor}" _avic_send_position)
  if(_avic_send_position EQUAL -1)
    message(FATAL_ERROR "AVIC Network Layer send hook anchor not found in datalink.c")
  endif()
  string(REPLACE "${_avic_send_anchor}" "${_avic_send_replacement}"
    _avic_datalink_content "${_avic_datalink_content}")
  if(NOT _avic_datalink_content MATCHES "AVIC_NETWORK_LAYER_SEND_CALLBACK")
    message(FATAL_ERROR "AVIC Network Layer send hook did not apply")
  endif()
  file(WRITE "${_avic_datalink}" "${_avic_datalink_content}")
endif()

set(_avic_datalink_header "${bacnet_stack_SOURCE_DIR}/src/bacnet/datalink/datalink.h")
if(NOT EXISTS "${_avic_datalink_header}")
  message(FATAL_ERROR "Pinned BACnet Stack datalink.h is unavailable for AVIC send hook declaration")
endif()
file(READ "${_avic_datalink_header}" _avic_datalink_header_content)
if(NOT _avic_datalink_header_content MATCHES "datalink_set_send_callback")
  set(_avic_header_include_anchor [=[#include "bacnet/bacdef.h"]=])
  set(_avic_header_include_replacement [=[#include "bacnet/bacdef.h"
#include "bacnet/bacaddr.h"
#include "bacnet/npdu.h"]=])
  string(FIND "${_avic_datalink_header_content}" "${_avic_header_include_anchor}" _avic_header_include_position)
  if(_avic_header_include_position EQUAL -1)
    message(FATAL_ERROR "AVIC datalink.h include anchor not found")
  endif()
  string(REPLACE "${_avic_header_include_anchor}" "${_avic_header_include_replacement}"
    _avic_datalink_header_content "${_avic_datalink_header_content}")
  set(_avic_header_declaration_anchor [=[BACNET_STACK_EXPORT
uint16_t datalink_receive]=])
  set(_avic_header_declaration_replacement [=[BACNET_STACK_EXPORT
void datalink_set_send_callback(
    int (*callback)(BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned));

BACNET_STACK_EXPORT
uint16_t datalink_receive]=])
  string(FIND "${_avic_datalink_header_content}" "${_avic_header_declaration_anchor}" _avic_header_declaration_position)
  if(_avic_header_declaration_position EQUAL -1)
    message(FATAL_ERROR "AVIC datalink.h declaration anchor not found")
  endif()
  string(REPLACE "${_avic_header_declaration_anchor}" "${_avic_header_declaration_replacement}"
    _avic_datalink_header_content "${_avic_datalink_header_content}")
  file(WRITE "${_avic_datalink_header}" "${_avic_datalink_header_content}")
endif()