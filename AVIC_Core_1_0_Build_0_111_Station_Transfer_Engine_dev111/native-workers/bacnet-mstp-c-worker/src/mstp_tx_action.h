#ifndef AVIC_MSTP_TX_ACTION_H
#define AVIC_MSTP_TX_ACTION_H

#include "mstp_fsm.h"
#include "mstp_frame.h"

#include <stddef.h>
#include <stdint.h>

typedef enum avic_mstp_tx_status {
    AVIC_MSTP_TX_OK = 0,
    AVIC_MSTP_TX_NO_FRAME,
    AVIC_MSTP_TX_NULL_ARGUMENT,
    AVIC_MSTP_TX_UNSUPPORTED_ACTION,
    AVIC_MSTP_TX_PAYLOAD_REQUIRED,
    AVIC_MSTP_TX_INVALID_METADATA,
    AVIC_MSTP_TX_ENCODE_FAILED
} avic_mstp_tx_status;

/*
 * Encodes a single FSM transmit action. Application payload is mandatory for
 * SEND_QUEUED_FRAME and SEND_REPLY; control frames carry no payload. This
 * function never writes to a UART and never changes FSM state.
 */
avic_mstp_tx_status avic_mstp_tx_encode_action(
    const avic_mstp_fsm_output *action,
    const uint8_t *payload,
    size_t payload_length,
    uint8_t *wire,
    size_t wire_capacity,
    size_t *wire_length);

const char *avic_mstp_tx_status_string(avic_mstp_tx_status status);

#endif
