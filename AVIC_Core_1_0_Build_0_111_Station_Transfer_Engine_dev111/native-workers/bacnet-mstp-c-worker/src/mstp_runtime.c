#include "mstp_runtime.h"

#include <stddef.h>

avic_mstp_runtime_status avic_mstp_runtime_send_action(
    avic_mstp_serial *serial,
    const avic_mstp_fsm_output *action,
    const uint8_t *payload,
    size_t payload_length,
    int timeout_ms)
{
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    size_t wire_length = 0u;
    if (!serial || !serial->configured || !action || timeout_ms <= 0 ||
        (!payload && payload_length != 0u))
        return AVIC_MSTP_RUNTIME_INVALID_ARGUMENT;

    avic_mstp_tx_status status = avic_mstp_tx_encode_action(
        action, payload, payload_length, wire, sizeof(wire), &wire_length);
    if (status == AVIC_MSTP_TX_NO_FRAME)
        return AVIC_MSTP_RUNTIME_NO_FRAME;
    if (status != AVIC_MSTP_TX_OK || wire_length == 0u)
        return AVIC_MSTP_RUNTIME_ENCODE_FAILED;
    if (!avic_mstp_serial_write_frame(serial, wire, wire_length, timeout_ms))
        return AVIC_MSTP_RUNTIME_SERIAL_FAILED;
    return AVIC_MSTP_RUNTIME_OK;
}
