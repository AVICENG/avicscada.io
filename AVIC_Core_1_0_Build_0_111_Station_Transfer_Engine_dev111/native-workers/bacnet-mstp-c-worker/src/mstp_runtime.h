#ifndef AVIC_MSTP_RUNTIME_H
#define AVIC_MSTP_RUNTIME_H

#include "mstp_serial_hal.h"
#include "mstp_tx_action.h"

/* Runtime transport result. No-frame FSM actions are successful no-ops. */
typedef enum avic_mstp_runtime_status {
    AVIC_MSTP_RUNTIME_OK = 0,
    AVIC_MSTP_RUNTIME_NO_FRAME,
    AVIC_MSTP_RUNTIME_INVALID_ARGUMENT,
    AVIC_MSTP_RUNTIME_ENCODE_FAILED,
    AVIC_MSTP_RUNTIME_SERIAL_FAILED
} avic_mstp_runtime_status;

/*
 * Connects the deterministic MAC FSM output to the TX codec and inherited
 * serial HAL. Payload-bearing actions require caller-supplied application
 * bytes; this layer never fabricates BACnet NPDU/APDU payloads.
 */
avic_mstp_runtime_status avic_mstp_runtime_send_action(
    avic_mstp_serial *serial,
    const avic_mstp_fsm_output *action,
    const uint8_t *payload,
    size_t payload_length,
    int timeout_ms);

#endif
