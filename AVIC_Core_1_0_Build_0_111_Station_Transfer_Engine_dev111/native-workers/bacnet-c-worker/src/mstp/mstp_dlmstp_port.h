#ifndef AVIC_MSTP_DLMSTP_PORT_H
#define AVIC_MSTP_DLMSTP_PORT_H

#include "mstp_config.h"
#include "mstp_serial_hal.h"
#include "bacnet/bacaddr.h"
#include "bacnet/npdu.h"
#include "bacnet/datalink/dlmstp.h"
#include "bacnet/datalink/mstp.h"
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_MSTP_RX_BUFFER_SIZE DLMSTP_MPDU_MAX
#define AVIC_MSTP_POLL_BYTE_BUDGET 64u

typedef struct avic_mstp_dlmstp_port {
    intptr_t inherited_handle;
    uint64_t generation;
    avic_mstp_config config;
    struct mstp_port_struct_t port;
    struct dlmstp_user_data_t user;
    struct dlmstp_rs485_driver driver;
    uint8_t rx_buffer[AVIC_MSTP_RX_BUFFER_SIZE];
    uint8_t tx_buffer[DLMSTP_MPDU_MAX];
    uint8_t pending_rx_byte;
    bool pending_rx_valid;
    bool transmitting;
    bool started;
    bool faulted;
    uint32_t last_activity_ms;
    uint16_t poll_bytes_consumed;
} avic_mstp_dlmstp_port;

/* The pinned upstream dlmstp.c exposes one process-global current-port
 * selector, while each port structure owns its FSM, queues and timers. This
 * adapter selects a port before every synchronous stack operation, allowing
 * multiple independent MS/TP ports to be time-sliced by one worker thread.
 *
 * IMPORTANT: this adapter is not yet wired into main.c's shared IP/MS/TP
 * Network Layer dispatch. Multi-port MS/TP adapter support alone is not full
 * Niagara BACnet Network parity. The serial handle remains Supervisor-owned
 * and is never closed here. */
/* Caller provides a zero-initialized session object that remains at a stable
 * address until stop. Multiple session objects may be active in one worker. */
avic_mstp_serial_status avic_mstp_dlmstp_port_start(
    avic_mstp_dlmstp_port *session,
    intptr_t inherited_handle,
    uint64_t generation,
    const avic_mstp_config *config);

/* Call from a monotonic service loop at least every 1 ms (<=5 ms jitter).
 * Returns one decoded BACnet NPDU length, or zero when no NPDU is ready. */
uint16_t avic_mstp_dlmstp_port_poll(
    avic_mstp_dlmstp_port *session,
    uint64_t generation,
    BACNET_ADDRESS *source,
    uint8_t *npdu,
    uint16_t capacity);

int avic_mstp_dlmstp_port_send(
    avic_mstp_dlmstp_port *session,
    uint64_t generation,
    const BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    uint8_t *npdu,
    unsigned npdu_length);

/* Reconfigure one selected session without changing physical-port identity. */
avic_mstp_serial_status avic_mstp_dlmstp_port_reconfigure(
    avic_mstp_dlmstp_port *session,
    uint64_t generation,
    const avic_mstp_config *config);

/* Invalidates the stack session; does not close/release Supervisor's handle. */
void avic_mstp_dlmstp_port_stop(avic_mstp_dlmstp_port *session,
                                 uint64_t generation);
bool avic_mstp_dlmstp_port_faulted(const avic_mstp_dlmstp_port *session);

#ifdef __cplusplus
}
#endif
void avic_mstp_dlmstp_port_cleanup(void);

#endif
