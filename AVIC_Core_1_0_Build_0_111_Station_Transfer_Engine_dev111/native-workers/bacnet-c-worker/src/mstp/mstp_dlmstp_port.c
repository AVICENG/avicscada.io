#include "mstp_dlmstp_port.h"

#include "bacnet/datalink/dlmstp.h"
#include "bacnet/datalink/mstp.h"
#include "bacnet/datalink/mstpdef.h"
#include "bacnet/basic/sys/mstimer.h"

#include <string.h>


/* The pinned dlmstp.c has one process-global current-port pointer, but its
 * protocol FSM and queues live in each mstp_port_struct_t. The worker is
 * single-threaded: select a port immediately before each stack operation so
 * several independent MS/TP FSMs can be time-sliced without sharing state. */
static avic_mstp_dlmstp_port *selected_session;
static bool mstimer_initialized;

static void select_session(avic_mstp_dlmstp_port *session)
{
    selected_session = session;
    dlmstp_set_interface(session ? (const char *)&session->port : NULL);
}

static uint32_t monotonic_ms(void)
{
    return (uint32_t)mstimer_now();
}

static uint32_t driver_silence_ms(void)
{
    uint32_t now;
    if (selected_session == NULL) return UINT32_MAX;
    now = monotonic_ms();
    return now - selected_session->last_activity_ms;
}

static void driver_silence_reset(void)
{
    if (selected_session != NULL) {
        selected_session->last_activity_ms = monotonic_ms();
    }
}

static bool driver_read(uint8_t *byte)
{
    avic_mstp_dlmstp_port *s = selected_session;
    uint8_t next = 0u;
    size_t count = 0u;

    if (s == NULL || !s->started || s->faulted) return false;
    if (byte == NULL) {
        /* dlmstp_receive() calls read(NULL) to ask whether another byte is
         * immediately available. Never prefetch beyond this poll's budget. */
        if (s->pending_rx_valid) return true;
        if (s->poll_bytes_consumed >= AVIC_MSTP_POLL_BYTE_BUDGET) return false;
        if (avic_mstp_serial_read(s->inherited_handle, &next, 1u, &count)
                != AVIC_MSTP_SERIAL_OK) {
            s->faulted = true;
            return false;
        }
        if (count == 0u) return false;
        s->pending_rx_byte = next;
        s->pending_rx_valid = true;
        s->last_activity_ms = monotonic_ms();
        return true;
    }
    if (!s->pending_rx_valid) {
        if (s->poll_bytes_consumed >= AVIC_MSTP_POLL_BYTE_BUDGET) return false;
        if (avic_mstp_serial_read(s->inherited_handle, &next, 1u, &count)
                != AVIC_MSTP_SERIAL_OK) {
            s->faulted = true;
            return false;
        }
        if (count == 0u) return false;
        s->pending_rx_byte = next;
        s->pending_rx_valid = true;
        s->last_activity_ms = monotonic_ms();
    }
    *byte = s->pending_rx_byte;
    s->pending_rx_valid = false;
    s->poll_bytes_consumed++;
    return true;
}

static void driver_send(const uint8_t *bytes, uint16_t length)
{
    avic_mstp_dlmstp_port *s = selected_session;
    if (s == NULL || !s->started || s->faulted || bytes == NULL ||
        length == 0u) {
        if (s != NULL) s->faulted = true;
        return;
    }
    s->transmitting = true;
    if (avic_mstp_serial_write_all(s->inherited_handle, bytes, length)
            != AVIC_MSTP_SERIAL_OK) {
        s->faulted = true;
    }
    s->last_activity_ms = monotonic_ms();
    s->transmitting = false;
}

static bool driver_transmitting(void)
{
    return selected_session != NULL && selected_session->transmitting;
}

static uint32_t driver_baud_rate(void)
{
    return selected_session == NULL ? 0u : selected_session->config.baud_rate;
}

static bool driver_baud_rate_set(uint32_t baud)
{
    avic_mstp_dlmstp_port *s = selected_session;
    avic_mstp_config candidate;
    if (s == NULL || !s->started || s->faulted) return false;
    if (s->config.baud_rate == baud) return true;
    candidate = s->config;
    candidate.baud_rate = baud;
    if (avic_mstp_serial_configure_inherited(s->inherited_handle, &candidate)
            != AVIC_MSTP_SERIAL_OK) {
        return false;
    }
    s->config = candidate;
    return true;
}

static uint32_t driver_silence_milliseconds(void)
{
    return driver_silence_ms();
}

static void driver_silence_reset_callback(void)
{
    driver_silence_reset();
}

avic_mstp_serial_status avic_mstp_dlmstp_port_start(
    avic_mstp_dlmstp_port *session,
    intptr_t inherited_handle,
    uint64_t generation,
    const avic_mstp_config *config)
{
    avic_mstp_serial_status status;
    avic_mstp_config selected_config;
    if (session == NULL || config == NULL || generation == 0u || session->started) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    /* The worker stores the parsed config inside session and passes
     * &session->config here. Preserve it before clearing per-session FSM state;
     * otherwise memset() erases the input through this aliased pointer. */
    selected_config = *config;
    if (avic_mstp_config_validate(&selected_config) != AVIC_MSTP_CONFIG_OK) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    memset(session, 0, sizeof(*session));
    session->inherited_handle = inherited_handle;
    session->generation = generation;
    session->config = selected_config;
    config = &selected_config;
    status = avic_mstp_serial_configure_inherited(inherited_handle, config);
    if (status != AVIC_MSTP_SERIAL_OK) return status;

    /* Initialize the pinned stack's monotonic millisecond clock before any
     * generic dlmstp timer callback is used. */
    if (!mstimer_initialized) {
        mstimer_init();
        mstimer_initialized = true;
    }
    session->last_activity_ms = monotonic_ms();
    session->driver.init = NULL;
    session->driver.send = driver_send;
    session->driver.read = driver_read;
    session->driver.transmitting = driver_transmitting;
    session->driver.baud_rate = driver_baud_rate;
    session->driver.baud_rate_set = driver_baud_rate_set;
    session->driver.silence_milliseconds = driver_silence_milliseconds;
    session->driver.silence_reset = driver_silence_reset_callback;

    session->user.RS485_Driver = &session->driver;
    session->port.UserData = &session->user;
    session->port.InputBuffer = session->rx_buffer;
    session->port.InputBufferSize = (uint16_t)sizeof(session->rx_buffer);
    session->port.OutputBuffer = session->tx_buffer;
    session->port.OutputBufferSize = (uint16_t)sizeof(session->tx_buffer);
    session->port.This_Station = config->station_mac;
    session->port.Nmax_master = config->max_master;
    session->port.Nmax_info_frames = config->max_info_frames;
    session->port.SlaveNodeEnabled =
        config->node_role == AVIC_MSTP_NODE_SLAVE;
    session->port.ZeroConfigEnabled = false;
    session->port.CheckAutoBaud = false;
    session->port.Tframe_abort = DEFAULT_Tframe_abort;
    session->port.Treply_delay = DEFAULT_Treply_delay;
    session->port.Treply_timeout = DEFAULT_Treply_timeout;
    session->port.Tusage_timeout = DEFAULT_Tusage_timeout;
    session->port.Tturnaround_timeout =
        (uint8_t)((40000u + config->baud_rate - 1u) / config->baud_rate);

    session->started = true;
    select_session(session);
    if (!dlmstp_init((const char *)&session->port)) {
        session->started = false;
        select_session(NULL);
        return AVIC_MSTP_SERIAL_CONFIG_FAILED;
    }
    dlmstp_set_mac_address(config->station_mac);
    dlmstp_set_max_master(config->max_master);
    dlmstp_set_max_info_frames(config->max_info_frames);
    /* Upstream MSTP_Init clamps Tframe_abort to its conservative 95 ms
     * default. Its baud setter recalculates the bit-time value only when
     * Tframe_abort <= 7, so seed that sentinel after init and let the pinned
     * upstream formula derive 60 bit times for this actual UART speed. */
    session->port.Tframe_abort = 1u;
    dlmstp_set_baud_rate(config->baud_rate);
    driver_silence_reset();
    return AVIC_MSTP_SERIAL_OK;
}

uint16_t avic_mstp_dlmstp_port_poll(
    avic_mstp_dlmstp_port *session,
    uint64_t generation,
    BACNET_ADDRESS *source,
    uint8_t *npdu,
    uint16_t capacity)
{
    if (session == NULL || generation == 0u ||
        generation != session->generation || !session->started ||
        session->faulted || source == NULL || npdu == NULL || capacity == 0u) {
        return 0u;
    }
    /* Upstream dlmstp_receive() runs the receive and node FSMs synchronously.
     * Bound byte work per call so continuous line traffic cannot starve the
     * Supervisor IPC loop; a prefetched byte remains pending for next poll. */
    select_session(session);
    session->poll_bytes_consumed = 0u;
    return dlmstp_receive(source, npdu, capacity, 0u);
}

int avic_mstp_dlmstp_port_send(
    avic_mstp_dlmstp_port *session,
    uint64_t generation,
    const BACNET_ADDRESS *destination,
    BACNET_NPDU_DATA *npdu_data,
    uint8_t *npdu,
    unsigned npdu_length)
{
    BACNET_ADDRESS target;
    if (session == NULL || generation == 0u ||
        generation != session->generation || !session->started ||
        session->faulted || npdu_data == NULL || npdu == NULL) {
        return 0;
    }
    select_session(session);
    /* The shared Network Layer represents fan-out broadcasts with an
     * empty link address. Convert that sentinel to the real MS/TP broadcast
     * MAC; dlmstp_send_pdu() must never see an empty destination here. */
    if (destination == NULL || destination->mac_len == 0u) {
        dlmstp_get_broadcast_address(&target);
    } else {
        target = *destination;
        /* Match Niagara BBacnetMstpLinkLayer: a node must not submit an
         * NPDU addressed back to its own MS/TP MAC. */
        if (target.mac_len != 0u &&
            target.mac[0] == session->config.station_mac) {
            return 0;
        }
    }
    return dlmstp_send_pdu(&target, npdu_data, npdu, npdu_length);
}

avic_mstp_serial_status avic_mstp_dlmstp_port_reconfigure(
    avic_mstp_dlmstp_port *session,
    uint64_t generation,
    const avic_mstp_config *config)
{
    avic_mstp_config previous;
    avic_mstp_serial_status status;
    if (session == NULL || config == NULL ||
        generation == 0u || generation != session->generation ||
        !session->started || session->faulted ||
        strcmp(session->config.serial_port, config->serial_port) != 0) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    if (avic_mstp_config_validate(config) != AVIC_MSTP_CONFIG_OK) {
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    select_session(session);
    previous = session->config;
    status = avic_mstp_serial_configure_inherited(session->inherited_handle,
                                                   config);
    if (status != AVIC_MSTP_SERIAL_OK) return status;
    session->config = *config;
    /* Keep upstream's baud-derived 60-bit Tframe_abort instead of its
     * conservative startup default when baud changes at runtime. */
    session->port.Tframe_abort = 1u;
    dlmstp_set_baud_rate(config->baud_rate);
    dlmstp_set_mac_address(config->station_mac);
    dlmstp_set_max_master(config->max_master);
    dlmstp_set_max_info_frames(config->max_info_frames);
    if (previous.node_role != config->node_role) {
        session->port.SlaveNodeEnabled =
            config->node_role == AVIC_MSTP_NODE_SLAVE;
    }
    return AVIC_MSTP_SERIAL_OK;
}

void avic_mstp_dlmstp_port_stop(avic_mstp_dlmstp_port *session,
                                 uint64_t generation)
{
    if (session == NULL || generation == 0u ||
        generation != session->generation) return;
    session->started = false;
    session->pending_rx_valid = false;
    session->transmitting = false;
    if (selected_session == session) {
        select_session(NULL);
    }
    session->inherited_handle = (intptr_t)-1;
    session->generation = 0u;
    /* Deliberately do not close the handle: Supervisor owns the lease. */
}

/* The generic single-thread dlmstp.c core owns no OS thread, mutex, or
 * serial descriptor. Platform dlmstp_cleanup() implementations are therefore
 * intentionally not linked: the Supervisor owns inherited handles and this
 * adapter owns only caller-allocated per-port state. datalink_cleanup() still
 * calls the upstream API, so provide its resource-free counterpart here. */

bool avic_mstp_dlmstp_port_faulted(const avic_mstp_dlmstp_port *session)
{
    return session == NULL || session->faulted;
}
