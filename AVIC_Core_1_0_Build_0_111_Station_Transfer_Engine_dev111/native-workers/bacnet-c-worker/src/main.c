#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include "bacnet_network_ports.h"
#include "bacnet_network_layer.h"
#include "bacnet_network_link.h"
#include "mstp/mstp_config.h"
#include "mstp/mstp_dlmstp_port.h"
#include "mstp/mstp_serial_hal.h"
#include <stdint.h>
#include <errno.h>
#include <limits.h>
#include <float.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#include <rpc.h>
#else
#include <uuid/uuid.h>
#include <poll.h>
#include <unistd.h>
#endif

#include "bacnet/bacdef.h"
#include "bacnet/bacapp.h"
#include "bacnet/bacaddr.h"
#include "bacnet/npdu.h"
#include "bacnet/bacdcode.h"
#include "bacnet_source_address.h"
#include "bacnet/cov.h"
#include "bacnet/basic/service/h_ccov.h"
#include "bacnet/basic/service/h_ucov.h"
#include "bacnet/dcc.h"
#include "bacnet/bacstr.h"
#include "bacnet/iam.h"
#include "bacnet/ihave.h"
#include "bacnet/whohas.h"
#include "value_codec.h"
#include "bacnet_status_flags.h"
#include "bacnet_client_cov_registry.h"
#include "bacnet_rpm_plan.h"

extern uint32_t avic_bacnet_segmented_ack_reassembled_count(void);

#include "bacnet_object_type_metadata.h"
#include "telemetry_publisher.h"
#include "bacnet_server_file_service.h"
#include "bacnet_server_cov_service.h"
#include "bacnet_server_device_service.h"
#include "bacnet_server_object_service.h"
#include "bacnet_schedule_wire.h"
#include "bacnet_server_cov_transport.h"
#include "bacnet_server_cov_worker.h"
#include "bacnet/rp.h"
#include "bacnet/rpm.h"
#include "bacnet/readrange.h"
#include "bacnet/datetime.h"
#include "bacnet/baclog.h"
#include "bacnet/apdu.h"
#include "bacnet/basic/binding/address.h"
#include "bacnet/basic/object/device.h"
#include "bacnet/basic/service/h_iam.h"
#include "bacnet/basic/service/h_ihave.h"
#include "bacnet/basic/service/s_whohas.h"
#include "bacnet/basic/service/h_whois.h"
#include "bacnet/basic/service/s_whois.h"
#include "bacnet/whois.h"
#include "bacnet/basic/service/h_apdu.h"
#include "bacnet/basic/service/s_rp.h"
#include "bacnet/basic/service/s_wp.h"
#include "bacnet/basic/service/s_cov.h"
#include "bacnet/timesync.h"
#include "bacnet_server_value_codec.h"
#include "bacnet/basic/service/s_rpm.h"
#include "bacnet/basic/service/s_readrange.h"
#include "bacnet/basic/tsm/tsm.h"
#include "bacnet/basic/sys/mstimer.h"
#include "bacnet/basic/npdu/h_npdu.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/datalink/dlenv.h"

#define MAX_FRAME (1024u * 1024u)
#define MAX_VALUE_BYTES 4096u
#define COV_RESULT_RETENTION_MS 60000u
/* Niagara BBacnetNetworkLayer defaults routerEntryLifetime to one day;
 * its getter clamps configured values to at least five minutes. */
#define AVIC_BACNET_ROUTER_ENTRY_LIFETIME_MS (24u * 60u * 60u * 1000u)
#define AVIC_BACNET_ROUTER_ENTRY_MIN_LIFETIME_MS (5u * 60u * 1000u)
static int monotonic_milliseconds(uint64_t *value);

/* Monotonic per-process sequence for independently completed BACnet readbacks.
 * Worker identity + Station generation fence the sequence across restarts. */
static uint64_t worker_readback_sequence = 0u;

static int next_worker_readback_evidence(
    uint64_t *sequence, json_int_t *observed_at_ns)
{
    uint64_t observed_ms = 0u;
    if (!sequence || !observed_at_ns ||
        worker_readback_sequence == UINT64_MAX ||
        !monotonic_milliseconds(&observed_ms) ||
        observed_ms > (uint64_t)INT64_MAX / 1000000u) {
        return 0;
    }
    worker_readback_sequence += 1u;
    *sequence = worker_readback_sequence;
    *observed_at_ns = (json_int_t)(observed_ms * 1000000u);
    return 1;
}

/* Protocol deadlines use a monotonic clock, never loop-count estimates or wall time. */
static int monotonic_milliseconds(uint64_t *value) {
    if (!value) return 0;
#ifdef _WIN32
    *value = (uint64_t)GetTickCount64();
    return 1;
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0;
    *value = (uint64_t)now.tv_sec * 1000u + (uint64_t)now.tv_nsec / 1000000u;
    return 1;
#endif
}

typedef struct {
    char port_id[AVIC_BACNET_MAX_PORT_ID_BYTES + 1u];
    uint16_t network_number;
    intptr_t inherited_handle;
    avic_mstp_dlmstp_port session;
    avic_bacnet_network_link link;
    int started;
} mstp_runtime_port_t;

#define AVIC_BACNET_WORKER_MAX_MSTP_PORTS AVIC_BACNET_MAX_NETWORK_PORTS

typedef struct {
    char installation_id[129], project_id[129], station_id[129];
    char driver_instance_id[129], worker_id[37];
    uint64_t generation, incoming_sequence, outgoing_sequence;
    int initialized, supervisor_handshake, configured, started, stopping;
    int ip_datalink_started;
    avic_bacnet_telemetry_publisher *telemetry;
    char host[64];
    unsigned port, local_port, network_number, device_instance, timeout_ms;
    uint64_t router_entry_lifetime_ms;
    avic_bacnet_network_ports network_ports;
    avic_bacnet_network_layer network_layer;
    avic_bacnet_network_link ip_network_link;
    mstp_runtime_port_t *mstp_ports;
    size_t mstp_port_count;
    size_t receive_cursor;
} worker_t;

static worker_t *active_cov_worker;
static worker_t *active_network_worker;
static uint16_t active_receive_network;
/* The receive pump records the next frame's port separately from the active
 * APDU callback context. This keeps nested dispatch from losing its parent. */
static uint16_t pending_receive_network;
static unsigned active_receive_depth;

static int worker_age_router_table(worker_t *worker)
{
    uint64_t now_ms = 0u;
    if (worker == NULL || !monotonic_milliseconds(&now_ms)) return 0;
    avic_bacnet_network_layer_set_time(&worker->network_layer, now_ms);
    (void)avic_bacnet_network_layer_purge_expired(
        &worker->network_layer, now_ms,
        worker->router_entry_lifetime_ms != 0u ?
            worker->router_entry_lifetime_ms :
            AVIC_BACNET_ROUTER_ENTRY_LIFETIME_MS);
    return 1;
}

uint16_t avic_bacnet_worker_active_receive_network(void)
{
    return active_receive_network;
}

static void worker_datalink_maintenance_timer(void)
{
    /* The BACnet/IP datalink owns UDP maintenance; MS/TP sessions are
     * advanced by their per-port pollers and do not require an IP socket. */
    if (active_network_worker == NULL ||
        active_network_worker->ip_datalink_started) {
        datalink_maintenance_timer(1u);
    }
}

static void worker_disable_faulted_mstp_port(
    worker_t *worker, mstp_runtime_port_t *port)
{
    if (worker == NULL || port == NULL || !port->started ||
        !avic_mstp_dlmstp_port_faulted(&port->session))
        return;
    fprintf(stderr, "BACnet MS/TP port %s entered a faulted state\n",
        port->port_id);
    (void)avic_bacnet_network_layer_set_port_enabled(
        &worker->network_layer, port->network_number, 0u);
    (void)avic_bacnet_network_ports_set_enabled(
        &worker->network_ports, port->network_number, 0u);
    avic_mstp_dlmstp_port_stop(&port->session, worker->generation);
    port->started = 0;
}

static uint16_t worker_datalink_receive(
    BACNET_ADDRESS *source, uint8_t *npdu, uint16_t capacity,
    unsigned timeout_ms)
{
    worker_t *worker = active_network_worker;
    if (worker == NULL)
        return datalink_receive(source, npdu, capacity, timeout_ms);
    const size_t ip_offset = worker->ip_datalink_started ? 1u : 0u;
    const size_t link_count = worker->mstp_port_count + ip_offset;
    if (link_count == 0u) return 0u;
    for (size_t offset = 0u; offset < link_count; ++offset) {
        size_t index = (worker->receive_cursor + offset) % link_count;
        uint16_t received = 0u;
        if (ip_offset != 0u && index == 0u) {
            received = avic_bacnet_network_link_receive(
                &worker->ip_network_link, source, npdu, capacity);
            if (received > 0u) {
                pending_receive_network = (uint16_t)worker->network_number;
                worker->receive_cursor = (index + 1u) % link_count;
                return received;
            }
            continue;
        }
        const size_t mstp_index = index - ip_offset;
        if (mstp_index >= worker->mstp_port_count) continue;
        mstp_runtime_port_t *port = &worker->mstp_ports[mstp_index];
        if (!port->started) continue;
        received = avic_bacnet_network_link_receive(
            &port->link, source, npdu, capacity);
        worker_disable_faulted_mstp_port(worker, port);
        if (received > 0u) {
            pending_receive_network = port->network_number;
            worker->receive_cursor = (index + 1u) % link_count;
            return received;
        }
    }
    pending_receive_network = worker->ip_datalink_started
        ? (uint16_t)worker->network_number
        : (worker->mstp_port_count != 0u
            ? worker->mstp_ports[0].network_number
            : (uint16_t)worker->network_number);
    worker->receive_cursor = (worker->receive_cursor + 1u) % link_count;
    /* Every configured ingress is polled through its registered Network
     * Layer link above. Falling back to the legacy datalink receive path can
     * consume a frame outside its registered port context and bypass the
     * shared IP/MS-TP scheduler. The outer Worker loop owns the next poll. */
    (void)timeout_ms;
    return 0u;
}

/*
 * The Stack's datalink hook has two legitimate payload forms: application
 * APDUs (including TSM retries) and already encoded NPDUs. Distinguish the
 * latter by version, reserved control bits and the typed network-message bit;
 * never by an unqualified byte-prefix check.
 */
static int bacnet_station_pdu_is_encoded_npdu(
    const BACNET_NPDU_DATA *npdu_data, const uint8_t *pdu, unsigned pdu_length)
{
    return npdu_data != NULL && pdu != NULL && pdu_length >= 2u &&
        pdu[0] == 0x01u && (pdu[1] & 0x50u) == 0u &&
        (((pdu[1] & 0x80u) != 0u) ==
            (npdu_data->network_layer_message != 0u));
}

static int bacnet_station_network_send(
    BACNET_ADDRESS *destination, BACNET_NPDU_DATA *npdu_data,
    uint8_t *pdu, unsigned pdu_length)
{
    int is_encoded_npdu;
    if (active_network_worker == NULL || npdu_data == NULL ||
        !worker_age_router_table(active_network_worker))
        return 0;
    is_encoded_npdu = bacnet_station_pdu_is_encoded_npdu(
        npdu_data, pdu, pdu_length);
    if (active_receive_network != 0u) {
        if (is_encoded_npdu) {
            return avic_bacnet_network_layer_send_npdu_from_network(
                &active_network_worker->network_layer,
                active_receive_network, destination, npdu_data,
                pdu, pdu_length);
        }
        return avic_bacnet_network_layer_send_from_network(
            &active_network_worker->network_layer,
            active_receive_network, destination, npdu_data,
            pdu, pdu_length);
    }
    if (is_encoded_npdu) {
        return avic_bacnet_network_layer_send_npdu_to_destination(
            &active_network_worker->network_layer,
            destination, npdu_data, pdu, pdu_length);
    }
    return avic_bacnet_network_layer_send_to_destination(
        &active_network_worker->network_layer,
        destination, npdu_data, pdu, pdu_length);
}


static int bacnet_network_deliver_to_station(
    void *context, const BACNET_ADDRESS *source,
    const uint8_t *npdu, uint16_t npdu_length)
{
    BACNET_ADDRESS station_source;
    (void)context;
    if (source == NULL || npdu == NULL || npdu_length == 0u) return 0;
    station_source = *source;
    npdu_handler(&station_source, (uint8_t *)npdu, npdu_length);
    return 1;
}

static void dispatch_bacnet_network_npdu_on_port(
    worker_t *worker, uint16_t ingress_network,
    BACNET_ADDRESS *source, uint8_t *npdu, uint16_t npdu_length)
{
    avic_bacnet_network_result result;
    uint16_t previous_receive_network;
    if (worker == NULL || source == NULL || npdu == NULL ||
        npdu_length == 0u) return;
    if (!worker_age_router_table(worker)) {
        fprintf(stderr, "BACnet Network Layer cannot age router entries: monotonic clock unavailable\n");
        return;
    }
    /*
     * Niagara routes every received APDU through the owning Network Layer
     * port. Keep that ingress identity active while the APDU handler runs:
     * server replies, COV peer identities and routed acknowledgements must
     * use the same physical/network ingress, including frames consumed by
     * the idle receive loop (not only synchronous client transactions).
     * Keep link_source as a link-layer address; the ingress network is
     * carried separately into the Network Layer and Station source builder.
     */
    previous_receive_network = active_receive_network;
    ++active_receive_depth;
    active_receive_network = ingress_network;
    result = avic_bacnet_network_layer_receive(
        &worker->network_layer, ingress_network,
        source, npdu, npdu_length);
    if (active_receive_depth > 0u) --active_receive_depth;
    active_receive_network = active_receive_depth > 0u
        ? previous_receive_network : 0u;
    if (result != AVIC_BACNET_NETWORK_OK) {
        fprintf(stderr, "BACnet Network Layer dropped NPDU on network %u: %s\n",
            (unsigned)ingress_network,
            avic_bacnet_network_result_string(result));
    }
}

static void dispatch_bacnet_network_npdu(
    BACNET_ADDRESS *source, uint8_t *npdu, uint16_t npdu_length)
{
    if (active_network_worker == NULL) {
        npdu_handler(source, npdu, npdu_length);
        return;
    }
    uint16_t ingress_network = pending_receive_network;
    pending_receive_network = 0u;
    if (ingress_network == 0u) {
        ingress_network = active_network_worker->ip_datalink_started
            ? (uint16_t)active_network_worker->network_number
            : (active_network_worker->mstp_port_count != 0u
                ? active_network_worker->mstp_ports[0].network_number
                : (uint16_t)active_network_worker->network_number);
    }
    /* The pending ingress hint is now consumed. The port-aware handler owns
     * active_receive_network for the callback and restores its parent value,
     * including when a nested receive is dispatched synchronously. */
    dispatch_bacnet_network_npdu_on_port(
        active_network_worker, ingress_network, source, npdu, npdu_length);
}
static BACNET_ADDRESS active_cov_source;
static int active_cov_source_valid;

static void cov_notification_publish(BACNET_COV_DATA *notification);
static void cov_confirmed_notification_handler(
    uint8_t *request, uint16_t length, BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data);
static void cov_unconfirmed_notification_handler(
    uint8_t *request, uint16_t length, BACNET_ADDRESS *source);

static BACNET_COV_NOTIFICATION confirmed_cov_callback = {
    NULL, cov_notification_publish
};
static BACNET_COV_NOTIFICATION unconfirmed_cov_callback = {
    NULL, cov_notification_publish
};

static BACNET_ADDRESS read_target;
static uint8_t read_invoke_id;
static int read_state;
static uint8_t read_data[MAX_VALUE_BYTES];
static unsigned read_data_length;
static unsigned read_error_class, read_error_code, read_abort_reason, read_reject_reason;
static uint32_t expected_object_type, expected_object_instance, expected_property_id, expected_array_index;
static BACNET_ADDRESS write_target;
static uint8_t write_invoke_id;
static int write_state;
static unsigned write_error_class, write_error_code, write_abort_reason, write_reject_reason;
#define MAX_HISTORY_BYTES 65536u
static BACNET_ADDRESS history_target;
static uint8_t history_invoke_id;
static int history_state;
static uint8_t history_data[MAX_HISTORY_BYTES];
static unsigned history_data_length;
static BACNET_BIT_STRING history_result_flags;
static uint32_t history_first_sequence, history_item_count;
static uint32_t expected_history_object_type, expected_history_object_instance;
static uint32_t expected_history_item_limit, requested_history_first_sequence;
static int history_first_sequence_fallback;
static int expected_history_by_time;
static unsigned history_error_class, history_error_code, history_abort_reason, history_reject_reason;

#define BACNET_RPM_MAX_SPECS 4096u
#define BACNET_RPM_MAX_VALUES 8192u
typedef struct {
    uint32_t object_type, object_instance, property_id, array_index;
    int seen;
    json_t *record;
} rpm_expected_result_t;
static BACNET_ADDRESS rpm_target;
static uint8_t rpm_invoke_id;
static int rpm_state;
static uint32_t rpm_device_instance;
static rpm_expected_result_t rpm_expected[BACNET_RPM_MAX_VALUES];
static unsigned rpm_expected_count, rpm_result_count, rpm_next_expected_index;
static unsigned rpm_error_class, rpm_error_code, rpm_abort_reason, rpm_reject_reason;
static int rpm_last_state;
static unsigned rpm_last_error_class, rpm_last_error_code, rpm_last_abort_reason, rpm_last_reject_reason;
/* Measured BACnet application bytes from the last successful RPM group.
 * Used to size the next group against the negotiated APDU instead of assuming
 * every discovered object has the same response size. */
static uint64_t rpm_response_data_bytes, rpm_last_response_data_bytes;
static uint32_t rpm_response_value_count, rpm_last_response_value_count;
static uint32_t rpm_max_response_value_bytes, rpm_last_max_response_value_bytes;
static int rpm_all_mode, rpm_all_saw_all;
static uint32_t rpm_all_object_type, rpm_all_object_instance;
static json_t *rpm_all_results;

#define BACNET_DISCOVERY_MAX 128u
typedef struct {
    uint32_t device_instance;
    uint16_t network_number;
    unsigned max_apdu;
    int segmentation;
    uint16_t vendor_id;
    BACNET_ADDRESS source;
    int address_conflict;
} discovery_entry_t;
static discovery_entry_t discovery_entries[BACNET_DISCOVERY_MAX];
static unsigned discovery_count;
static unsigned discovery_limit;
static uint32_t discovery_low, discovery_high;
static int discovery_overflow;

#define BACNET_WHO_HAS_MAX_RESULTS 128u
typedef struct {
    uint32_t device_instance;
    uint32_t object_type;
    uint32_t object_instance;
    BACNET_ADDRESS source;
    char object_name[256];
} who_has_entry_t;
static who_has_entry_t who_has_entries[BACNET_WHO_HAS_MAX_RESULTS];
static unsigned who_has_count;
static int who_has_overflow;
static int who_has_active;
static int32_t who_has_low, who_has_high;
static int who_has_filter_by_name;
static BACNET_OBJECT_ID who_has_expected_object;
static char who_has_expected_name[256];
static unsigned who_has_i_have_received;
static unsigned who_has_i_have_rejected_source;
static unsigned who_has_i_have_decode_errors;
static unsigned who_has_i_have_rejected_device;
static unsigned who_has_i_have_rejected_object;
static unsigned who_has_i_have_rejected_name;
static unsigned who_has_i_have_invalid_name;

#define MAX_COV_CLIENT_TRANSACTIONS 255u
typedef struct {
    int active;
    BACNET_ADDRESS target;
    uint8_t invoke_id;
    uint8_t request_id;
    uint32_t device_instance;
    uint32_t timeout_ms;
    uint64_t started_ms;
    char operation[16];
    int state;
    unsigned error_class, error_code;
    unsigned abort_reason, reject_reason;
    uint32_t process_identifier;
    uint32_t object_type;
    uint32_t object_instance;
    uint32_t property_identifier;
    uint32_t array_index;
    int property_subscription;
} cov_client_transaction_t;

static cov_client_transaction_t cov_client_transactions[MAX_COV_CLIENT_TRANSACTIONS];

static cov_client_transaction_t *cov_client_find_request(uint8_t request_id)
{
    /* Request IDs remain unique while a transaction result is retained.
     * Prefer a pending transaction defensively if corrupted/stale state ever
     * creates a duplicate; normal submission rejects every retained ID. */
    for (unsigned i = 0; i < MAX_COV_CLIENT_TRANSACTIONS; ++i) {
        cov_client_transaction_t *transaction = &cov_client_transactions[i];
        if (transaction->active && transaction->request_id == request_id &&
            transaction->state == 0)
            return transaction;
    }
    for (unsigned i = 0; i < MAX_COV_CLIENT_TRANSACTIONS; ++i) {
        cov_client_transaction_t *transaction = &cov_client_transactions[i];
        if (transaction->active && transaction->request_id == request_id)
            return transaction;
    }
    return NULL;
}

/*
 * A Station request ID is not reusable while its terminal result is retained.
 * The status RPC is keyed only by request_id, so allowing a second transaction
 * to coexist would make a later status read ambiguous (and could return the
 * older transaction's ACK/error after both transactions become terminal).
 */
static int cov_client_has_request(uint8_t request_id)
{
    for (unsigned i = 0; i < MAX_COV_CLIENT_TRANSACTIONS; ++i) {
        const cov_client_transaction_t *transaction = &cov_client_transactions[i];
        if (transaction->active && transaction->request_id == request_id)
            return 1;
    }
    return 0;
}

static cov_client_transaction_t *cov_client_find_invoke(
    const BACNET_ADDRESS *source, uint8_t invoke_id)
{
    if (!source) return NULL;
    for (unsigned i = 0; i < MAX_COV_CLIENT_TRANSACTIONS; ++i) {
        cov_client_transaction_t *transaction = &cov_client_transactions[i];
        if (transaction->active && transaction->state == 0 &&
            transaction->invoke_id == invoke_id &&
            address_match(&transaction->target, source))
            return transaction;
    }
    return NULL;
}

static cov_client_transaction_t *cov_client_allocate(void)
{
    for (unsigned i = 0; i < MAX_COV_CLIENT_TRANSACTIONS; ++i) {
        if (!cov_client_transactions[i].active) {
            memset(&cov_client_transactions[i], 0,
                sizeof(cov_client_transactions[i]));
            cov_client_transactions[i].active = 1;
            return &cov_client_transactions[i];
        }
    }
    return NULL;
}

static void cov_client_release(cov_client_transaction_t *transaction)
{
    if (!transaction) return;
    if (transaction->invoke_id != 0u &&
        !tsm_invoke_id_free(transaction->invoke_id))
        tsm_free_invoke_id(transaction->invoke_id);
    memset(transaction, 0, sizeof(*transaction));
}

/* Advance every outstanding client-side SubscribeCOV transaction from the
 * shared BACnet receive loop. This must run during ordinary idle operation,
 * not only while a discovery command happens to be executing. */
static void cov_client_tick(uint64_t now_ms)
{
    for (unsigned i = 0; i < MAX_COV_CLIENT_TRANSACTIONS; ++i) {
        cov_client_transaction_t *transaction = &cov_client_transactions[i];
        if (!transaction->active) continue;
        if (transaction->state == 0 &&
            (now_ms < transaction->started_ms ||
             now_ms - transaction->started_ms >= transaction->timeout_ms ||
             tsm_invoke_id_failed(transaction->invoke_id))) {
            transaction->state = -5;
        }
        if (transaction->state != 0 &&
            now_ms >= transaction->started_ms &&
            now_ms - transaction->started_ms >=
                (uint64_t)transaction->timeout_ms + COV_RESULT_RETENTION_MS) {
            cov_client_release(transaction);
        }
    }
}

static int same_bacnet_source(const BACNET_ADDRESS *a, const BACNET_ADDRESS *b)
{
    return avic_bacnet_source_address_same(a, b);
}

static void who_has_i_have_handler(
    uint8_t *service_request, uint16_t service_len, BACNET_ADDRESS *src);

static void discovery_i_am_handler(uint8_t *service_request, uint16_t service_len,
                                   BACNET_ADDRESS *src) {
    uint32_t device_instance = 0;
    unsigned max_apdu = 0;
    int segmentation = 0;
    uint16_t vendor_id = 0;
    if (!src || bacnet_iam_request_decode(service_request, service_len,
            &device_instance, &max_apdu, &segmentation, &vendor_id) <= 0 ||
        device_instance > BACNET_MAX_INSTANCE ||
        device_instance < discovery_low || device_instance > discovery_high ||
        !avic_bacnet_source_address_is_unicast(src)) return;

    /* Device instance identity is scoped to a BACnet network. Retain the
     * ingress Network Number separately from the link-layer source so
     * duplicate instance numbers on isolated networks remain addressable. */
    uint16_t network_number = src->net != 0u
        ? src->net : active_receive_network;
    if (network_number == 0u || network_number == UINT16_MAX) return;
    for (unsigned i = 0; i < discovery_count; ++i) {
        discovery_entry_t *entry = &discovery_entries[i];
        if (entry->device_instance != device_instance ||
            entry->network_number != network_number) continue;
        if (same_bacnet_source(&entry->source, src)) return;
        entry->address_conflict = 1;
    }
    if (discovery_count >= discovery_limit || discovery_count >= BACNET_DISCOVERY_MAX) {
        discovery_overflow = 1;
        return;
    }
    discovery_entry_t *entry = &discovery_entries[discovery_count++];
    memset(entry, 0, sizeof(*entry));
    entry->device_instance = device_instance;
    entry->network_number = network_number;
    entry->max_apdu = max_apdu;
    entry->segmentation = segmentation;
    entry->vendor_id = vendor_id;
    entry->source = *src;
    for (unsigned i = 0; i + 1 < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == device_instance &&
            discovery_entries[i].network_number == network_number) {
            discovery_entries[i].address_conflict = 1;
            entry->address_conflict = 1;
        }
    }
}

static int read_exact(FILE *stream, uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fread(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return 1;
}
static int write_exact(FILE *stream, const uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fwrite(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return fflush(stream) == 0;
}
static int read_frame(json_t **out) {
    uint8_t h[4];
    int first = fgetc(stdin);
    if (first == EOF) return feof(stdin) ? 0 : -1;
    h[0] = (uint8_t)first;
    if (!read_exact(stdin, h + 1, 3)) return -1;
    uint32_t n = ((uint32_t)h[0] << 24) | ((uint32_t)h[1] << 16) | ((uint32_t)h[2] << 8) | h[3];
    if (n == 0 || n > MAX_FRAME) return -1;
    char *body = (char *)malloc((size_t)n);
    if (!body) return -1;
    if (!read_exact(stdin, (uint8_t *)body, n)) { free(body); return -1; }
    json_error_t error;
    *out = json_loadb(body, n, JSON_REJECT_DUPLICATES, &error);
    free(body);
    return *out && json_is_object(*out) ? 1 : -1;
}
static int write_frame(json_t *value) {
    char *body = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!body) {
        fprintf(stderr, "BACnet C Worker: unable to serialize IPC response JSON\\n");
        return 0;
    }
    size_t n = strlen(body);
    if (!n || n > MAX_FRAME) {
        fprintf(stderr, "BACnet C Worker: IPC response frame size %zu is invalid\\n", n);
        free(body);
        return 0;
    }
    uint8_t h[4] = {(uint8_t)(n >> 24), (uint8_t)(n >> 16), (uint8_t)(n >> 8), (uint8_t)n};
    int ok = write_exact(stdout, h, 4) && write_exact(stdout, (const uint8_t *)body, n);
    free(body);
    return ok;
}
static int make_uuid(char out[37]) {
#ifdef _WIN32
    UUID id; RPC_CSTR value = NULL;
    RPC_STATUS status = UuidCreate(&id);
    if (status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) return 0;
    if (UuidToStringA(&id, &value) != RPC_S_OK || !value) return 0;
    memcpy(out, value, 36); out[36] = 0; RpcStringFreeA(&value);
#else
    uuid_t id; uuid_generate_random(id); uuid_unparse_lower(id, out);
#endif
    return 1;
}
static const char *strval(json_t *o, const char *k) {
    json_t *v = json_object_get(o, k); return json_is_string(v) ? json_string_value(v) : NULL;
}
static int intval(json_t *o, const char *k, json_int_t *out) {
    json_t *v = json_object_get(o, k); if (!json_is_integer(v)) return 0;
    *out = json_integer_value(v); return 1;
}
static int copystr(char *dst, size_t cap, json_t *o, const char *key) {
    const char *s = strval(o, key); if (!s || !*s || strlen(s) >= cap) return 0;
    memcpy(dst, s, strlen(s) + 1); return 1;
}
static int uuid_ok(const char *s) {
    if (!s || strlen(s) != 36) return 0;
    for (int i=0;i<36;i++) {
        if (i==8||i==13||i==18||i==23) { if(s[i]!='-') return 0; }
        else if (!((s[i]>='0'&&s[i]<='9')||(s[i]>='a'&&s[i]<='f')||(s[i]>='A'&&s[i]<='F'))) return 0;
    }
    return 1;
}
static int secret_key(const char *key) {
    char k[96]; size_t n=0;
    for (const char *p=key; *p && n<sizeof(k)-1; ++p)
        if ((*p>='A'&&*p<='Z')||(*p>='a'&&*p<='z'))
            k[n++]=(char)((*p>='A'&&*p<='Z')?*p+32:*p);
    k[n]=0;
    return strstr(k,"password")||strstr(k,"secret")||strstr(k,"token")||
        strstr(k,"credential")||strstr(k,"privatekey")||strstr(k,"apikey");
}
static int has_secret(json_t *v) {
    if (json_is_object(v)) { const char *k; json_t *child;
        json_object_foreach(v,k,child) if(secret_key(k)||has_secret(child)) return 1;
    } else if(json_is_array(v)) { size_t i; json_t *child;
        json_array_foreach(v,i,child) if(has_secret(child)) return 1;
    }
    return 0;
}
static json_t *error_payload(const char *code,const char *message) {
    return json_pack("{s:s,s:s}","code",code,"message",message);
}
static int object_has_only_keys(json_t *object,
                               const char *const *allowed, size_t allowed_count) {
    if (!json_is_object(object)) return 0;
    const char *key;
    json_t *value;
    json_object_foreach(object, key, value) {
        (void)value;
        int found = 0;
        for (size_t i = 0; i < allowed_count; ++i) {
            if (strcmp(key, allowed[i]) == 0) { found = 1; break; }
        }
        if (!found) return 0;
    }
    return 1;
}

static int valid_bacnet_ip_config_keys(json_t *payload) {
    static const char *const allowed[] = {
        "protocol", "host", "port", "local_port", "network_number", "device_instance", "timeout_ms",
        "data_plane", "point_bindings", "ports", "ip_port_id",
        "router_entry_lifetime_ms", "serial_port", "baud_rate",
        "node_role", "station_mac", "max_master", "max_info_frames",
        "data_bits", "stop_bits", "parity", "direction_control"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

/* Read requests are a narrow, versioned surface: reject unreviewed options. */
static int valid_bacnet_read_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance",
        "property_id", "array_index", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}
static int valid_bacnet_write_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance", "property_id",
        "array_index", "priority", "value", "timeout_ms", "command_id",
        "reservation_sequence"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_bacnet_point_write_value(
    uint32_t object_type, const json_t *value)
{
    const char *kind;
    if (!json_is_object(value) || json_object_size((json_t *)value) != 2u)
        return 0;
    kind = json_string_value(json_object_get((json_t *)value, "kind"));
    if (!kind || !json_object_get((json_t *)value, "value")) return 0;
    if (strcmp(kind, "null") == 0)
        return json_is_null(json_object_get((json_t *)value, "value")) &&
            (object_type == OBJECT_ANALOG_OUTPUT ||
             object_type == OBJECT_ANALOG_VALUE ||
             object_type == OBJECT_BINARY_OUTPUT ||
             object_type == OBJECT_BINARY_VALUE ||
             object_type == OBJECT_MULTI_STATE_OUTPUT ||
             object_type == OBJECT_MULTI_STATE_VALUE);
    switch (object_type) {
        case OBJECT_ANALOG_OUTPUT:
        case OBJECT_ANALOG_VALUE:
            return strcmp(kind, "real") == 0 &&
                json_is_number(json_object_get((json_t *)value, "value"));
        case OBJECT_BINARY_OUTPUT:
        case OBJECT_BINARY_VALUE:
            return strcmp(kind, "boolean") == 0 &&
                json_is_boolean(json_object_get((json_t *)value, "value"));
        case OBJECT_MULTI_STATE_OUTPUT:
        case OBJECT_MULTI_STATE_VALUE:
            return strcmp(kind, "enumerated") == 0 &&
                json_is_integer(json_object_get((json_t *)value, "value")) &&
                json_integer_value(json_object_get((json_t *)value, "value")) >= 1;
        default:
            return 0;
    }
}

/* Compare the independently decoded Priority_Array slot with the
 * requested application value. Present_Value is not authoritative here:
 * a higher-priority writer may legitimately determine the effective value. */
static int valid_schedule_discovery_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "timeout_ms", "offset", "limit"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_point_object_enumeration_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "timeout_ms", "offset", "limit"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_point_property_discovery_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_point_array_discovery_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance",
        "property_id", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int same_scope(worker_t *w,json_t *r) {
    json_int_t g;
    return copystr(w->installation_id,sizeof(w->installation_id),r,"installation_id") &&
      copystr(w->project_id,sizeof(w->project_id),r,"project_id") &&
      copystr(w->station_id,sizeof(w->station_id),r,"station_id") &&
      copystr(w->driver_instance_id,sizeof(w->driver_instance_id),r,"driver_instance_id") &&
      copystr(w->worker_id,sizeof(w->worker_id),r,"worker_id") && uuid_ok(w->worker_id) &&
      intval(r,"generation",&g) && g>0 && (w->generation=(uint64_t)g)>0;
}
static int scope_ok(worker_t *w,json_t *r) {
    json_int_t g; return intval(r,"generation",&g)&&g>0&&(uint64_t)g==w->generation &&
      strval(r,"installation_id")&&!strcmp(strval(r,"installation_id"),w->installation_id) &&
      strval(r,"project_id")&&!strcmp(strval(r,"project_id"),w->project_id) &&
      strval(r,"station_id")&&!strcmp(strval(r,"station_id"),w->station_id) &&
      strval(r,"driver_instance_id")&&!strcmp(strval(r,"driver_instance_id"),w->driver_instance_id) &&
      strval(r,"worker_id")&&!strcmp(strval(r,"worker_id"),w->worker_id);
}
static json_t *response(worker_t *w,json_t *request,const char *kind,json_t *payload) {
    json_t *r=json_deep_copy(request); char id[37];
    if(!r||!make_uuid(id)){if(r)json_decref(r);return NULL;}
    json_object_set_new(r,"message_id",json_string(id));
    json_object_set_new(r,"kind",json_string(kind));
    json_object_set_new(r,"sequence",json_integer((json_int_t)++w->outgoing_sequence));
    json_object_set_new(r,"correlation_id",json_deep_copy(json_object_get(request,"message_id")));
    json_object_set_new(r,"payload",payload); return r;
}
static int parse_ipv4(const char *s,unsigned port,BACNET_ADDRESS *a) {
    unsigned oct[4]={0}; const char *p=s;
    if(!s||!a||port<1||port>65535) return 0;
    for(unsigned i=0;i<4;i++){unsigned digits=0;
        while(*p>='0'&&*p<='9'){unsigned digit=(unsigned)(*p-'0');if(oct[i]>(255u-digit)/10u)return 0;oct[i]=oct[i]*10u+digit;p++;digits++;}
        if(!digits)return 0;
        if(i<3){if(*p!='.')return 0;p++;}else if(*p)return 0;
    }
    memset(a,0,sizeof(*a)); for(unsigned i=0;i<4;i++)a->mac[i]=(uint8_t)oct[i];
    a->mac[4]=(uint8_t)(port>>8);a->mac[5]=(uint8_t)port;a->mac_len=6;return 1;
}
static void ack_handler(uint8_t *bytes,uint16_t len,BACNET_ADDRESS *src,BACNET_CONFIRMED_SERVICE_ACK_DATA *meta) {
    BACNET_READ_PROPERTY_DATA d={0};
    if(!meta || !src || !address_match(&read_target,src) || meta->invoke_id!=read_invoke_id)return;
    /* The pinned BACnet stack does not reassemble segmented ComplexACKs.
     * Never decode one segment as a complete ReadProperty-ACK. */
    if (meta->segmented_message || meta->more_follows) {
        read_state = -1;
        return;
    }
    int n=rp_ack_decode_service_request(bytes,len,&d);
    if(n != (int)len || !avic_bacnet_read_ack_matches(
           expected_object_type, expected_object_instance, expected_property_id, expected_array_index,
           (uint32_t)d.object_type, d.object_instance, (uint32_t)d.object_property, (uint32_t)d.array_index) ||
       d.application_data_len<=0 ||
       (unsigned)d.application_data_len>sizeof(read_data)){read_state=-1;return;}
    memcpy(read_data,d.application_data,(size_t)d.application_data_len);
    read_data_length=(unsigned)d.application_data_len;read_state=1;
}

static void history_ack_handler(
    uint8_t *bytes, uint16_t len, BACNET_ADDRESS *src,
    BACNET_CONFIRMED_SERVICE_ACK_DATA *meta)
{
    if (!meta || !src || !address_match(&history_target, src) ||
        meta->invoke_id != history_invoke_id || history_state != 0) return;
    /* Do not treat an individual segmented ComplexACK fragment as a
     * complete ReadRange-ACK; reassembly is not implemented in this stack. */
    if (meta->segmented_message || meta->more_follows) {
        history_state = -1;
        return;
    }
    BACNET_READ_RANGE_DATA decoded = { 0 };
    int consumed = rr_ack_decode_service_request(bytes, len, &decoded);
    if (consumed <= 0 || consumed != (int)len ||
        (uint32_t)decoded.object_type != expected_history_object_type ||
        decoded.object_instance != expected_history_object_instance ||
        decoded.object_property != PROP_LOG_BUFFER ||
        decoded.application_data_len < 0 ||
        (unsigned)decoded.application_data_len > sizeof(history_data) ||
        decoded.ItemCount > expected_history_item_limit ||
        (decoded.application_data_len > 0 && !decoded.application_data)) {
        history_state = -1;
        return;
    }
    history_data_length = (unsigned)decoded.application_data_len;
    if (history_data_length > 0u)
        memcpy(history_data, decoded.application_data, history_data_length);
    history_result_flags = decoded.ResultFlags;
    // BACnet ReadRange-ACK requires FirstSequenceNumber for non-empty
    // RR_BY_TIME responses. Falling back to the caller's sequence cursor
    // would silently relabel timestamp-selected records in the Rust archive.
    if (expected_history_by_time && decoded.ItemCount > 0u &&
        decoded.FirstSequence == 0u) {
        history_state = -1;
        return;
    }
    history_first_sequence_fallback = decoded.FirstSequence == 0u;
    history_first_sequence = history_first_sequence_fallback
        ? requested_history_first_sequence : decoded.FirstSequence;
    history_item_count = decoded.ItemCount;
    history_state = 1;
}

static void rpm_property_callback(uint32_t device_id, BACNET_READ_PROPERTY_DATA *data)
{
    if (!data || device_id != rpm_device_instance || rpm_state != 0) {
        rpm_state = -1;
        return;
    }
    if (rpm_all_mode) {
        if ((uint32_t)data->object_type != rpm_all_object_type ||
            data->object_instance != rpm_all_object_instance ||
            !rpm_all_results || rpm_result_count >= BACNET_RPM_MAX_VALUES) {
            rpm_state = -1;
            return;
        }
        uint64_t value_bytes = data->application_data_len > 0
            ? (uint64_t)data->application_data_len : 0u;
        uint64_t record_bytes = value_bytes + 12u;
        rpm_response_data_bytes = UINT64_MAX - rpm_response_data_bytes < record_bytes
            ? UINT64_MAX : rpm_response_data_bytes + record_bytes;
        if (rpm_response_value_count < UINT32_MAX) rpm_response_value_count++;
        if (value_bytes > rpm_max_response_value_bytes)
            rpm_max_response_value_bytes = value_bytes > UINT32_MAX
                ? UINT32_MAX : (uint32_t)value_bytes;
        uint32_t property_id = (uint32_t)data->object_property;
        if (property_id == (uint32_t)PROP_ALL) rpm_all_saw_all = 1;
        json_t *record = json_pack("{s:i,s:I,s:i,s:I,s:o}",
            "object_type", (int)rpm_all_object_type,
            "object_instance", (json_int_t)rpm_all_object_instance,
            "property_id", (int)property_id,
            "array_index", (json_int_t)data->array_index,
            "object", json_pack("{s:i,s:I}",
                "object_type", (int)rpm_all_object_type,
                "object_instance", (json_int_t)rpm_all_object_instance));
        if (!record) {
            rpm_state = -1;
            return;
        }
        if (data->error_class == ERROR_CLASS_PROPERTY &&
            data->error_code == ERROR_CODE_SUCCESS &&
            data->application_data && data->application_data_len > 0) {
            json_t *value = avic_bacnet_decode_application_value_or_sequence(
                data->application_data, (size_t)data->application_data_len);
            if (value) {
                json_object_set_new(record, "typed_value", value);
                json_object_set_new(record, "status", json_string("success"));
            } else {
                json_object_set_new(record, "status", json_string("decode_error"));
            }
        } else {
            json_object_set_new(record, "status", json_string("property_error"));
            json_object_set_new(record, "error_class",
                json_integer((json_int_t)data->error_class));
            json_object_set_new(record, "error_code",
                json_integer((json_int_t)data->error_code));
        }
        if (json_array_append(rpm_all_results, record) != 0) {
            json_decref(record);
            rpm_state = -1;
            return;
        }
        json_decref(record);
        rpm_result_count++;
        return;
    }
    if (rpm_next_expected_index >= rpm_expected_count) {
        rpm_state = -1;
        return;
    }
    rpm_expected_result_t *match = &rpm_expected[rpm_next_expected_index];
    if (match->object_type != (uint32_t)data->object_type ||
        match->object_instance != data->object_instance ||
        match->property_id != (uint32_t)data->object_property ||
        match->array_index != (uint32_t)data->array_index || match->seen) {
        /* Niagara rejects any object/property result that is out of spec order. */
        rpm_state = -1;
        return;
    }
    uint64_t value_bytes = data->application_data_len > 0
        ? (uint64_t)data->application_data_len : 0u;
    uint64_t record_bytes = value_bytes + 12u;
    rpm_response_data_bytes = UINT64_MAX - rpm_response_data_bytes < record_bytes
        ? UINT64_MAX : rpm_response_data_bytes + record_bytes;
    if (rpm_response_value_count < UINT32_MAX) rpm_response_value_count++;
    if (value_bytes > rpm_max_response_value_bytes)
        rpm_max_response_value_bytes = value_bytes > UINT32_MAX
            ? UINT32_MAX : (uint32_t)value_bytes;
    json_t *record = json_pack("{s:i,s:I,s:i,s:I,s:o}",
        "object_type", (int)match->object_type,
        "object_instance", (json_int_t)match->object_instance,
        "property_id", (int)match->property_id,
        "array_index", (json_int_t)match->array_index,
        "object", json_pack("{s:i,s:I}",
            "object_type", (int)match->object_type,
            "object_instance", (json_int_t)match->object_instance));
    if (!record) {
        rpm_state = -1;
        return;
    }
    json_object_set_new(record, "application_data_length",
        json_integer(data->application_data_len > 0 ? data->application_data_len : 0));
    if (data->error_class == ERROR_CLASS_PROPERTY &&
        data->error_code == ERROR_CODE_SUCCESS &&
        data->application_data && data->application_data_len > 0) {
        json_t *value = avic_bacnet_decode_application_value_or_sequence(
            data->application_data, (size_t)data->application_data_len);
        if (!value || json_object_set_new(record, "typed_value", value) != 0) {
            if (value) json_decref(value);
            json_decref(record);
            rpm_state = -1;
            return;
        }
        json_object_set_new(record, "status", json_string("success"));
    } else {
        json_object_set_new(record, "status", json_string("property_error"));
        json_object_set_new(record, "error_class",
            json_integer((json_int_t)data->error_class));
        json_object_set_new(record, "error_code",
            json_integer((json_int_t)data->error_code));
    }
    match->record = record;
    match->seen = 1;
    rpm_result_count++;
    rpm_next_expected_index++;
}

static void rpm_ack_handler(uint8_t *bytes, uint16_t len, BACNET_ADDRESS *src,
                            BACNET_CONFIRMED_SERVICE_ACK_DATA *meta)
{
    if (!meta || !src || !address_match(&rpm_target, src) ||
        meta->invoke_id != rpm_invoke_id || rpm_state != 0) return;
    /* RPM must only see a complete reassembled ComplexACK. */
    if (meta->segmented_message || meta->more_follows) {
        rpm_state = -1;
        return;
    }
    BACNET_READ_PROPERTY_DATA decoded = { 0 };
    rpm_ack_object_property_process(bytes, len, rpm_device_instance,
        &decoded, rpm_property_callback);
    if (rpm_state == 0) {
        if (rpm_all_mode)
            rpm_state = rpm_result_count > 0u ? 1 : -1;
        else
            rpm_state = rpm_result_count == rpm_expected_count ? 1 : -1;
    }
}

static void error_handler(BACNET_ADDRESS *src, uint8_t invoke,
                          BACNET_ERROR_CLASS c, BACNET_ERROR_CODE e)
{
    if (src && address_match(&read_target, src) && invoke == read_invoke_id) {
        read_error_class = (unsigned)c;
        read_error_code = (unsigned)e;
        read_state = -2;
    }
    if (src && address_match(&rpm_target, src) && invoke == rpm_invoke_id) {
        rpm_error_class = (unsigned)c;
        rpm_error_code = (unsigned)e;
        rpm_state = -2;
    }
    if (src && address_match(&history_target, src) &&
        invoke == history_invoke_id && history_state == 0) {
        history_error_class = (unsigned)c;
        history_error_code = (unsigned)e;
        history_state = -2;
    }
    if (src && address_match(&write_target, src) && invoke == write_invoke_id &&
        write_state == 0) {
        write_error_class = (unsigned)c;
        write_error_code = (unsigned)e;
        write_state = -2;
    }
    cov_client_transaction_t *cov_error =
        cov_client_find_invoke(src, invoke);
    if (cov_error) {
        cov_error->error_class = (unsigned)c;
        cov_error->error_code = (unsigned)e;
        cov_error->state = -2;
    }
    avic_bacnet_cov_transport_failure(src, invoke, (uint8_t)e);
}

static void abort_handler(BACNET_ADDRESS *src, uint8_t invoke,
                          uint8_t reason, bool server)
{
    (void)server;
    if (src && address_match(&read_target, src) && invoke == read_invoke_id) {
        read_abort_reason = reason;
        read_state = -3;
    }
    if (src && address_match(&rpm_target, src) && invoke == rpm_invoke_id) {
        rpm_abort_reason = reason;
        rpm_state = -3;
    }
    if (src && address_match(&history_target, src) &&
        invoke == history_invoke_id && history_state == 0) {
        history_abort_reason = reason;
        history_state = -3;
    }
    if (src && address_match(&write_target, src) && invoke == write_invoke_id &&
        write_state == 0) {
        write_abort_reason = reason;
        write_state = -3;
    }
    cov_client_transaction_t *cov_abort =
        cov_client_find_invoke(src, invoke);
    if (cov_abort) {
        cov_abort->abort_reason = reason;
        cov_abort->state = -3;
    }
    avic_bacnet_cov_transport_failure(src, invoke, reason);
}

static void reject_handler(BACNET_ADDRESS *src, uint8_t invoke, uint8_t reason)
{
    if (src && address_match(&read_target, src) && invoke == read_invoke_id) {
        read_reject_reason = reason;
        read_state = -4;
    }
    if (src && address_match(&rpm_target, src) && invoke == rpm_invoke_id) {
        rpm_reject_reason = reason;
        rpm_state = -4;
    }
    if (src && address_match(&history_target, src) &&
        invoke == history_invoke_id && history_state == 0) {
        history_reject_reason = reason;
        history_state = -4;
    }
    if (src && address_match(&write_target, src) && invoke == write_invoke_id &&
        write_state == 0) {
        write_reject_reason = reason;
        write_state = -4;
    }
    cov_client_transaction_t *cov_reject =
        cov_client_find_invoke(src, invoke);
    if (cov_reject) {
        cov_reject->reject_reason = reason;
        cov_reject->state = -4;
    }
    avic_bacnet_cov_transport_failure(src, invoke, reason);
}
static void cov_client_simple_ack(BACNET_ADDRESS *source, uint8_t invoke_id)
{
    cov_client_transaction_t *transaction =
        cov_client_find_invoke(source, invoke_id);
    if (!transaction) return;

    /* Apply the subscription synchronously in the correlated ACK callback.
     * Otherwise a notification arriving between SimpleACK and the next Host
     * status poll would be incorrectly dropped as an unknown subscription. */
    if (!avic_bacnet_cov_client_settle(
            1,
            &transaction->target,
            transaction->device_instance,
            transaction->process_identifier,
            transaction->object_type,
            transaction->object_instance,
            transaction->property_subscription,
            transaction->property_identifier,
            transaction->array_index,
            strcmp(transaction->operation, "unsubscribe") == 0)) {
        transaction->state = -6;
        return;
    }
    transaction->state = 1;
}

static void write_property_simple_ack(BACNET_ADDRESS *source, uint8_t invoke_id)
{
    if (source && address_match(&write_target, source) &&
        invoke_id == write_invoke_id && write_state == 0) {
        write_state = 1;
    }
}

static void cov_notification_simple_ack(BACNET_ADDRESS *source, uint8_t invoke_id)
{
    avic_bacnet_cov_transport_simple_ack(source, invoke_id);
}

static const discovery_entry_t *cov_notification_device(
    const BACNET_COV_DATA *notification)
{
    if (!notification || !active_cov_source_valid) return NULL;
    const uint32_t device_instance = notification->initiatingDeviceIdentifier;
    if (device_instance > BACNET_MAX_INSTANCE) return NULL;
    if ((uint32_t)notification->monitoredObjectIdentifier.type >= MAX_BACNET_OBJECT_TYPE
        || notification->monitoredObjectIdentifier.instance > BACNET_MAX_INSTANCE)
        return NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        const discovery_entry_t *entry = &discovery_entries[i];
        if (entry->device_instance == device_instance
            && !entry->address_conflict
            && address_match(&entry->source, &active_cov_source)) return entry;
    }
    return NULL;
}

static json_t *cov_application_value_json(
    const BACNET_APPLICATION_DATA_VALUE *value)
{
    uint8_t encoded[MAX_VALUE_BYTES];
    int length;
    if (!value) return NULL;
    length = bacapp_encode_data(encoded, value);
    if (length <= 0 || (size_t)length > sizeof(encoded)) return NULL;
    return avic_bacnet_decode_application_value_or_sequence(
        encoded, (size_t)length);
}

static int cov_client_notification_matches_subscription(
    const BACNET_COV_DATA *notification)
{
    if (!notification || !active_cov_source_valid ||
        !cov_notification_device(notification)) return 0;
    return avic_bacnet_cov_client_notification_matches(
        &active_cov_source, notification);
}

static void cov_notification_publish(BACNET_COV_DATA *notification)
{
    if (!active_cov_worker || !active_cov_worker->telemetry || !notification)
        return;
    if (!cov_client_notification_matches_subscription(notification)) return;
    const uint32_t device_instance = notification->initiatingDeviceIdentifier;
    const uint32_t object_type = (uint32_t)notification->monitoredObjectIdentifier.type;
    const uint32_t object_instance = notification->monitoredObjectIdentifier.instance;

    /* Status_Flags is decoded first so values in the same notification inherit
     * the exact object quality. A cold cache never invents GOOD: PollList will
     * establish flags before a later COV value is admitted. */
    for (BACNET_PROPERTY_VALUE *property = notification->listOfValues;
         property; property = property->next) {
        if ((uint32_t)property->propertyIdentifier != 111u) continue;
        if (property->propertyArrayIndex != BACNET_ARRAY_ALL) return;
        json_t *typed = cov_application_value_json(&property->value);
        if (!typed) return;
        uint32_t status_flags = 0u;
        int valid = avic_bacnet_status_flags_decode(typed, &status_flags);
        json_decref(typed);
        if (!valid) return;
        if (avic_bacnet_telemetry_update_status_flags(
                active_cov_worker->telemetry, device_instance, object_type,
                object_instance, status_flags) < 0) return;
    }

    for (BACNET_PROPERTY_VALUE *property = notification->listOfValues;
         property; property = property->next) {
        uint32_t property_id = (uint32_t)property->propertyIdentifier;
        if (property_id == 111u) continue;
        json_t *typed = cov_application_value_json(&property->value);
        if (!typed) continue;
        uint32_t array_index = property->propertyArrayIndex == BACNET_ARRAY_ALL
            ? UINT32_MAX : (uint32_t)property->propertyArrayIndex;
        int delivered = avic_bacnet_telemetry_publish_cov_read(
            active_cov_worker->telemetry, device_instance, object_type,
            object_instance, property_id, array_index, typed);
        if (delivered < 0) {
            fprintf(stderr, "BACnet COV: Station telemetry delivery failed for %u/%u property %u\\n",
                object_type, object_instance, property_id);
        }
        json_decref(typed);
    }
}

static void cov_confirmed_notification_handler(
    uint8_t *request, uint16_t length, BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    if (!source || !service_data) return;
    active_cov_source = *source;
    active_cov_source_valid = 1;
    handler_ccov_notification(request, length, source, service_data);
    active_cov_source_valid = 0;
    memset(&active_cov_source, 0, sizeof(active_cov_source));
}

static void cov_unconfirmed_notification_handler(
    uint8_t *request, uint16_t length, BACNET_ADDRESS *source)
{
    if (!source) return;
    active_cov_source = *source;
    active_cov_source_valid = 1;
    handler_ucov_notification(request, length, source);
    active_cov_source_valid = 0;
    memset(&active_cov_source, 0, sizeof(active_cov_source));
}

static int parse_mstp_port_config(
    json_t *value, size_t index, mstp_runtime_port_t *runtime,
    uint16_t *network_number)
{
    static const char *const allowed[] = {
        "port_id", "network_number", "serial_port", "baud_rate",
        "node_role", "station_mac", "max_master", "max_info_frames",
        "data_bits", "stop_bits", "parity", "direction_control"
    };
    json_int_t number;
    const char *text;
    avic_mstp_config *config;
    if (!json_is_object(value) ||
        !object_has_only_keys(value, allowed, sizeof(allowed) / sizeof(allowed[0])) ||
        !runtime || !network_number)
        return 0;
    memset(runtime, 0, sizeof(*runtime));
    config = &runtime->session.config;
    if (!copystr(runtime->port_id, sizeof(runtime->port_id), value, "port_id") ||
        !intval(value, "network_number", &number) ||
        number < 1 || number > AVIC_BACNET_MAX_NETWORK_NUMBER)
        return 0;
    *network_number = (uint16_t)number;
    runtime->network_number = *network_number;
    if (!copystr(config->serial_port, sizeof(config->serial_port), value, "serial_port") ||
        !intval(value, "baud_rate", &number) || number < 1 || number > UINT32_MAX)
        return 0;
    config->baud_rate = (uint32_t)number;
    text = strval(value, "node_role");
    if (text == NULL) return 0;
    if (strcmp(text, "master") == 0) config->node_role = AVIC_MSTP_NODE_MASTER;
    else if (strcmp(text, "slave") == 0) config->node_role = AVIC_MSTP_NODE_SLAVE;
    else return 0;
    if (!intval(value, "station_mac", &number) || number < 0 || number > 254)
        return 0;
    if ((config->node_role == AVIC_MSTP_NODE_MASTER && number > 127) ||
        (config->node_role == AVIC_MSTP_NODE_SLAVE && number < 128))
        return 0;
    config->station_mac = (uint8_t)number;
    if (!intval(value, "max_master", &number) || number < 1 || number > 127)
        return 0;
    config->max_master = (uint8_t)number;
    if (!intval(value, "max_info_frames", &number) || number < 1 || number > 255)
        return 0;
    config->max_info_frames = (uint8_t)number;
    if (!intval(value, "data_bits", &number) || number != 8)
        return 0;
    config->data_bits = (uint8_t)number;
    if (!intval(value, "stop_bits", &number) || number != 1)
        return 0;
    config->stop_bits = (uint8_t)number;
    text = strval(value, "parity");
    if (text == NULL || strlen(text) != 1u || text[0] != 'N') return 0;
    config->parity = text[0];
    text = strval(value, "direction_control");
    if (text == NULL) return 0;
    if (strcmp(text, "none") == 0) config->direction_control = AVIC_MSTP_DIRECTION_NONE;
    else if (strcmp(text, "rts_active_high") == 0) config->direction_control = AVIC_MSTP_DIRECTION_RTS_ACTIVE_HIGH;
    else if (strcmp(text, "rts_active_low") == 0) config->direction_control = AVIC_MSTP_DIRECTION_RTS_ACTIVE_LOW;
    else if (strcmp(text, "kernel_rs485") == 0) config->direction_control = AVIC_MSTP_DIRECTION_KERNEL_RS485;
    else return 0;
    if (avic_mstp_config_validate(config) != AVIC_MSTP_CONFIG_OK)
        return 0;
    if (avic_mstp_serial_parse_inherited_handle_at(
            index, &runtime->inherited_handle) != AVIC_MSTP_SERIAL_OK)
        return 0;
    return 1;
}

static int configure_mstp_ports(worker_t *w, json_t *payload)
{
    avic_bacnet_network_ports next_network_ports;
    json_t *array = json_object_get(payload, "ports");
    size_t count = json_is_array(array) ? json_array_size(array) : 0u;
    static const char *const legacy_keys[] = {
        "serial_port", "baud_rate", "node_role", "station_mac",
        "max_master", "max_info_frames", "data_bits", "stop_bits",
        "parity", "direction_control"
    };
    if (count > AVIC_BACNET_WORKER_MAX_MSTP_PORTS) return 0;
    /* Build the new port registry off to the side. A malformed later entry
     * must not leave earlier ports partially registered for a retry. */
    next_network_ports = w->network_ports;
    if (count == 0u) {
        if (array != NULL && !json_is_array(array)) return 0;
        for (size_t key_index = 0u;
             key_index < sizeof(legacy_keys) / sizeof(legacy_keys[0]);
             ++key_index) {
            if (json_object_get(payload, legacy_keys[key_index]) != NULL)
                return 0;
        }
        size_t retained = 0u;
        for (size_t i = 0u; i < next_network_ports.count; ++i) {
            if (next_network_ports.items[i].transport != AVIC_BACNET_PORT_MSTP)
                next_network_ports.items[retained++] = next_network_ports.items[i];
        }
        next_network_ports.count = retained;
        w->network_ports = next_network_ports;
        free(w->mstp_ports);
        w->mstp_ports = NULL;
        w->mstp_port_count = 0u;
        return 1;
    }
    mstp_runtime_port_t *ports = calloc(count, sizeof(*ports));
    if (ports == NULL) return 0;
    json_t *first_port = json_array_get(array, 0u);
    if (!json_is_object(first_port)) {
        free(ports);
        return 0;
    }
    for (size_t key_index = 0u;
         key_index < sizeof(legacy_keys) / sizeof(legacy_keys[0]);
         ++key_index) {
        json_t *legacy_value = json_object_get(payload, legacy_keys[key_index]);
        json_t *port_value = json_object_get(first_port, legacy_keys[key_index]);
        if (legacy_value != NULL &&
            (port_value == NULL || !json_equal(legacy_value, port_value))) {
            free(ports);
            return 0;
        }
    }
    for (size_t i = 0u; i < count; ++i) {
        uint16_t network_number = 0u;
        if (!parse_mstp_port_config(
                json_array_get(array, i), i, &ports[i], &network_number) ||
            avic_bacnet_network_ports_add(
                &next_network_ports, ports[i].port_id, network_number,
                AVIC_BACNET_PORT_MSTP, ports[i].inherited_handle, 1u) !=
                AVIC_BACNET_PORTS_OK) {
            free(ports);
            return 0;
        }
    }
    w->network_ports = next_network_ports;
    free(w->mstp_ports);
    w->mstp_ports = ports;
    w->mstp_port_count = count;
    return 1;
}

static void worker_cleanup_ip_datalink(worker_t *worker)
{
    if (worker != NULL && worker->ip_datalink_started) {
        datalink_cleanup();
        worker->ip_datalink_started = 0;
    }
}

static int start_stack(worker_t *w) {
    char local_port[16], broadcast_port[16];
    const avic_bacnet_network_port *ip_port = NULL;
    if (avic_bacnet_network_ports_validate_runtime_topology(
            &w->network_ports) != AVIC_BACNET_PORTS_OK)
        return 0;
    for (size_t i = 0u; i < w->network_ports.count; ++i) {
        const avic_bacnet_network_port *candidate = &w->network_ports.items[i];
        if (candidate->enabled == 0u ||
            candidate->transport != AVIC_BACNET_PORT_IP) continue;
        if (ip_port != NULL) return 0;
        ip_port = candidate;
    }
    /* Disabled configured ports remain in the Station registry but must not
     * be counted as live datalinks. Niagara keeps disabled network ports in
     * the network configuration without starting their transport. */
    if ((ip_port == NULL && w->mstp_port_count == 0u) ||
        avic_bacnet_network_ports_enabled_count(&w->network_ports) !=
            w->mstp_port_count + (ip_port != NULL ? 1u : 0u))
        return 0;
    if (ip_port != NULL) {
        snprintf(local_port, sizeof(local_port), "%u", w->local_port);
        snprintf(broadcast_port, sizeof(broadcast_port), "%u", w->port);
#ifdef _WIN32
        if (_putenv_s("BACNET_IP_PORT", local_port) != 0 ||
            _putenv_s("BACNET_IP_BROADCAST_PORT", broadcast_port) != 0) return 0;
#else
        if (setenv("BACNET_IP_PORT", local_port, 1) != 0 ||
            setenv("BACNET_IP_BROADCAST_PORT", broadcast_port, 1) != 0) return 0;
#endif
    }
    Device_Set_Object_Instance_Number(w->device_instance); Device_Init(NULL); address_init();
    avic_bacnet_server_file_service_set_publisher(w->telemetry);
    avic_bacnet_server_cov_service_set_publisher(w->telemetry);
    avic_bacnet_server_device_service_set_publisher(w->telemetry);
    avic_bacnet_server_object_service_set_publisher(w->telemetry);
    avic_bacnet_server_file_service_register();
    avic_bacnet_server_cov_service_register();
    avic_bacnet_server_device_service_register();
    avic_bacnet_server_object_service_register();
    apdu_set_unconfirmed_handler(SERVICE_UNCONFIRMED_I_AM,discovery_i_am_handler);
    apdu_set_unconfirmed_handler(SERVICE_UNCONFIRMED_I_HAVE,who_has_i_have_handler);
    apdu_set_unconfirmed_handler(SERVICE_UNCONFIRMED_WHO_IS,handler_who_is);
    apdu_set_confirmed_ack_handler(SERVICE_CONFIRMED_READ_PROPERTY,ack_handler);
    apdu_set_confirmed_ack_handler(SERVICE_CONFIRMED_READ_PROP_MULTIPLE,rpm_ack_handler);
    apdu_set_confirmed_ack_handler(SERVICE_CONFIRMED_READ_RANGE, history_ack_handler);
    apdu_set_confirmed_simple_ack_handler(
        SERVICE_CONFIRMED_WRITE_PROPERTY, write_property_simple_ack);
    apdu_set_confirmed_simple_ack_handler(
        SERVICE_CONFIRMED_SUBSCRIBE_COV, cov_client_simple_ack);
    apdu_set_confirmed_simple_ack_handler(
        SERVICE_CONFIRMED_COV_NOTIFICATION, cov_notification_simple_ack);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_COV_NOTIFICATION, cov_confirmed_notification_handler);
    apdu_set_unconfirmed_handler(
        SERVICE_UNCONFIRMED_COV_NOTIFICATION, cov_unconfirmed_notification_handler);
    handler_ccov_notification_add(&confirmed_cov_callback);
    handler_ucov_notification_add(&unconfirmed_cov_callback);
    apdu_set_error_handler(SERVICE_CONFIRMED_READ_PROPERTY,error_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_READ_PROP_MULTIPLE,error_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_READ_RANGE, error_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_WRITE_PROPERTY, error_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_SUBSCRIBE_COV, error_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_COV_NOTIFICATION, error_handler);
    apdu_set_abort_handler(abort_handler); apdu_set_reject_handler(reject_handler);
    BACNET_ADDRESS local_address = {0};
    if (ip_port != NULL) {
        dlenv_init();
        w->ip_datalink_started = 1;
        datalink_get_my_address(&local_address);
        if (local_address.mac_len != 6u) {
            worker_cleanup_ip_datalink(w);
            return 0;
        }
    }
    avic_bacnet_network_layer_init(
        &w->network_layer, bacnet_network_deliver_to_station, w);
    if (ip_port != NULL) {
        avic_bacnet_network_link_init_ip(&w->ip_network_link);
        if (avic_bacnet_network_layer_add_port(
                &w->network_layer, ip_port->network_number,
                avic_bacnet_network_link_send,
                &w->ip_network_link) != AVIC_BACNET_NETWORK_OK) {
            worker_cleanup_ip_datalink(w);
            return 0;
        }
    }
    BACNET_ADDRESS station_source = { 0 };
    if (ip_port != NULL) {
        station_source.net = ip_port->network_number;
        station_source.len = local_address.mac_len;
        station_source.mac_len = local_address.mac_len;
        memcpy(station_source.adr, local_address.mac,
            local_address.mac_len);
        memcpy(station_source.mac, local_address.mac,
            local_address.mac_len);
    } else {
        /* The first MS/TP port supplies the default Station-originated source.
         * Replies use the distinct per-ingress source identity registered
         * for each link below. */
        const uint8_t station_mac = w->mstp_ports[0].session.config.station_mac;
        station_source.net = w->mstp_ports[0].network_number;
        station_source.len = 1u;
        station_source.mac_len = 1u;
        station_source.adr[0] = station_mac;
        station_source.mac[0] = station_mac;
    }
    if (ip_port != NULL &&
        avic_bacnet_network_layer_set_port_source_address(
            &w->network_layer, ip_port->network_number,
            &station_source) != AVIC_BACNET_NETWORK_OK) {
        worker_cleanup_ip_datalink(w);
        memset(&w->network_layer, 0, sizeof(w->network_layer));
        memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
        return 0;
    }
    for (size_t i = 0u; i < w->mstp_port_count; ++i) {
        mstp_runtime_port_t *port = &w->mstp_ports[i];
        if (avic_mstp_dlmstp_port_start(
                &port->session, port->inherited_handle, w->generation,
                &port->session.config) != AVIC_MSTP_SERIAL_OK) {
            avic_mstp_dlmstp_port_stop(&port->session, w->generation);
            for (size_t j = 0u; j < i; ++j) {
                avic_mstp_dlmstp_port_stop(
                    &w->mstp_ports[j].session, w->generation);
                w->mstp_ports[j].started = 0;
            }
            worker_cleanup_ip_datalink(w);
            memset(&w->network_layer, 0, sizeof(w->network_layer));
            memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
            return 0;
        }
        port->started = 1;
        avic_bacnet_network_link_init_mstp(
            &port->link, &port->session, w->generation);
        if (avic_bacnet_network_layer_add_port(
                &w->network_layer, port->network_number,
                avic_bacnet_network_link_send, &port->link) !=
                AVIC_BACNET_NETWORK_OK) {
            for (size_t j = 0u; j <= i; ++j) {
                avic_mstp_dlmstp_port_stop(
                    &w->mstp_ports[j].session, w->generation);
                w->mstp_ports[j].started = 0;
            }
            worker_cleanup_ip_datalink(w);
            memset(&w->network_layer, 0, sizeof(w->network_layer));
            memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
            return 0;
        }
        BACNET_ADDRESS port_source = { 0 };
        port_source.net = port->network_number;
        port_source.len = 1u;
        port_source.mac_len = 1u;
        port_source.adr[0] = port->session.config.station_mac;
        port_source.mac[0] = port->session.config.station_mac;
        if (avic_bacnet_network_layer_set_port_source_address(
                &w->network_layer, port->network_number,
                &port_source) != AVIC_BACNET_NETWORK_OK) {
            for (size_t j = 0u; j <= i; ++j) {
                avic_mstp_dlmstp_port_stop(
                    &w->mstp_ports[j].session, w->generation);
                w->mstp_ports[j].started = 0;
            }
            worker_cleanup_ip_datalink(w);
            memset(&w->network_layer, 0, sizeof(w->network_layer));
            memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
            return 0;
        }
    }
    /* All direct networks must be registered before selecting the local
     * source network; set_source_address validates that the network exists. */
    if (avic_bacnet_network_layer_set_source_address(
            &w->network_layer, &station_source) != AVIC_BACNET_NETWORK_OK) {
        for (size_t i = 0u; i < w->mstp_port_count; ++i) {
            if (w->mstp_ports[i].started) {
                avic_mstp_dlmstp_port_stop(
                    &w->mstp_ports[i].session, w->generation);
                w->mstp_ports[i].started = 0;
            }
        }
        worker_cleanup_ip_datalink(w);
        memset(&w->network_layer, 0, sizeof(w->network_layer));
        memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
        return 0;
    }
    for (size_t i = 0u; i < w->network_layer.port_count; ++i) {
        uint16_t network_number = w->network_layer.ports[i].network_number;
        if (avic_bacnet_network_layer_announce_port(
                &w->network_layer, network_number) != AVIC_BACNET_NETWORK_OK) {
            for (size_t j = 0u; j < w->mstp_port_count; ++j) {
                if (w->mstp_ports[j].started) {
                    avic_mstp_dlmstp_port_stop(
                        &w->mstp_ports[j].session, w->generation);
                    w->mstp_ports[j].started = 0;
                }
            }
            worker_cleanup_ip_datalink(w);
            memset(&w->network_layer, 0, sizeof(w->network_layer));
            memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
            return 0;
        }
    }
    /* Publish the direct-IP COV network only after every configured
     * Network Layer port has started and been announced. A partial startup
     * must not leave a usable wildcard-to-network binding behind. */
    if (!avic_bacnet_cov_transport_set_default_ip_network(
            ip_port != NULL ? ip_port->network_number : 0u)) {
        /* Keep startup failure atomic: the IP binding is published only
         * after port startup, but a rejected binding must also release every
         * MS/TP session already opened above. */
        for (size_t i = 0u; i < w->mstp_port_count; ++i) {
            if (w->mstp_ports[i].started) {
                avic_mstp_dlmstp_port_stop(
                    &w->mstp_ports[i].session, w->generation);
                w->mstp_ports[i].started = 0;
            }
        }
        worker_cleanup_ip_datalink(w);
        memset(&w->network_layer, 0, sizeof(w->network_layer));
        memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
        return 0;
    }
    active_network_worker = w;
    active_cov_worker = w;
    datalink_set_send_callback(bacnet_station_network_send);
    return 1;
}
static void stop_stack(worker_t *w) {
    datalink_set_send_callback(NULL);
    active_cov_worker = NULL;
    active_network_worker = NULL;
    active_receive_network = 0u;
    pending_receive_network = 0u;
    active_receive_depth = 0u;
    active_cov_source_valid = 0;
    for (unsigned i = 0; i < MAX_COV_CLIENT_TRANSACTIONS; ++i)
        cov_client_release(&cov_client_transactions[i]);
    avic_bacnet_cov_client_reset();
    avic_bacnet_server_file_service_set_publisher(NULL);
    avic_bacnet_server_cov_service_set_publisher(NULL);
    avic_bacnet_server_device_service_set_publisher(NULL);
    avic_bacnet_server_object_service_set_publisher(NULL);
    avic_bacnet_cov_transport_reset();
    avic_bacnet_cov_worker_reset();
    who_has_active = 0;
    who_has_count = 0u;
    for (size_t i = 0u; i < w->mstp_port_count; ++i) {
        if (w->mstp_ports[i].started) {
            avic_mstp_dlmstp_port_stop(
                &w->mstp_ports[i].session, w->generation);
            w->mstp_ports[i].started = 0;
        }
    }
    memset(&w->network_layer, 0, sizeof(w->network_layer));
    memset(&w->ip_network_link, 0, sizeof(w->ip_network_link));
    worker_cleanup_ip_datalink(w); read_invoke_id=0; read_state=0; rpm_invoke_id=0; rpm_state=0; history_invoke_id=0; history_state=0; write_invoke_id=0; write_state=0;
}
static void worker_release(worker_t *w)
{
    if (w == NULL) return;
    if (w->started) stop_stack(w);
    free(w->mstp_ports);
    w->mstp_ports = NULL;
    w->mstp_port_count = 0u;
}

static int valid_bacnet_discover_keys(json_t *payload) {
    static const char *const allowed[] = {
        "low_device_instance", "high_device_instance", "timeout_ms", "max_devices"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

/* Perform a ReadProperty and preserve raw application bytes separately from
 * value decoding. Niagara's Priority_Array check only tests whether the
 * property read succeeds; it does not require decoding the returned array. */
static int read_object_property_raw(
    const discovery_entry_t *entry,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    BACNET_ARRAY_INDEX array_index,
    unsigned timeout_ms,
    uint8_t *raw_output,
    size_t raw_capacity,
    size_t *raw_length)
{
    if (raw_length) *raw_length = 0u;
    if (!entry || !raw_output || !raw_length ||
        entry->device_instance > BACNET_MAX_INSTANCE ||
        !avic_bacnet_source_address_is_unicast(&entry->source) ||
        timeout_ms < 100u || timeout_ms > 30000u) {
        return 0;
    }
    read_target = entry->source;
    read_state = 0;
    read_data_length = 0;
    read_invoke_id = 0;
    expected_object_type = object_type;
    expected_object_instance = object_instance;
    expected_property_id = property_id;
    expected_array_index = (uint32_t)array_index;
    read_error_class = read_error_code = read_abort_reason = read_reject_reason = 0;
    address_add(entry->device_instance,
        entry->max_apdu ? entry->max_apdu : MAX_APDU, &entry->source);
    address_set_device_TTL(entry->device_instance, 0u, true);
    read_invoke_id = Send_Read_Property_Request(
        entry->device_instance, (BACNET_OBJECT_TYPE)object_type, object_instance,
        (BACNET_PROPERTY_ID)property_id, array_index);
    if (!read_invoke_id) return 0;

    uint64_t start_ms = 0, previous_ms = 0, now_ms = 0;
    uint64_t maintenance_ms = 0;
    if (!monotonic_milliseconds(&start_ms)) {
        read_state = -6;
    } else {
        previous_ms = start_ms;
        while (read_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                read_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= (uint64_t)timeout_ms) break;
            uint64_t remaining = (uint64_t)timeout_ms - elapsed;
            uint16_t receive_timeout =
                (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = {0};
            uint8_t rx[MAX_MPDU] = {0};
            uint16_t received =
                worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0) dispatch_bacnet_network_npdu(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                read_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds(
                (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                worker_datalink_maintenance_timer();
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(read_invoke_id) && read_state == 0) {
                read_state = -5;
            }
        }
    }
    int success = read_state == 1 && read_data_length > 0u &&
        read_data_length <= raw_capacity;
    if (success) {
        memcpy(raw_output, read_data, read_data_length);
        *raw_length = read_data_length;
    }
    if (read_invoke_id && !tsm_invoke_id_free(read_invoke_id)) {
        tsm_free_invoke_id(read_invoke_id);
    }
    read_invoke_id = 0;
    read_state = 0;
    return success;
}

static json_t *read_object_property(
    const discovery_entry_t *entry,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    BACNET_ARRAY_INDEX array_index,
    unsigned timeout_ms)
{
    uint8_t raw[MAX_VALUE_BYTES];
    size_t raw_length = 0u;
    if (!read_object_property_raw(entry, object_type, object_instance,
            property_id, array_index, timeout_ms,
            raw, sizeof(raw), &raw_length)) return NULL;
    return avic_bacnet_decode_application_value_or_sequence(raw, raw_length);
}

/* Station point samples carry the source device's four BACnet Status_Flags.
 * Never synthesize a GOOD-quality sample when the controller cannot provide
 * a valid four-bit Status_Flags value. */
static int read_object_status_flags(
    const discovery_entry_t *entry,
    uint32_t object_type,
    uint32_t object_instance,
    unsigned timeout_ms,
    uint32_t *flags)
{
    if (!entry || !flags) return 0;
    json_t *value = read_object_property(entry, object_type, object_instance,
        PROP_STATUS_FLAGS, BACNET_ARRAY_ALL, timeout_ms);
    if (!value) return 0;
    int valid = avic_bacnet_status_flags_decode(value, flags);
    json_decref(value);
    return valid;
}

/* Read the live Number_Of_States property before accepting a non-NULL
 * Multi-State Present_Value. The pure validator is shared with codec tests. */
static int multistate_present_value_in_range(
    const discovery_entry_t *entry,
    uint32_t object_type,
    uint32_t object_instance,
    const json_t *write_value,
    unsigned timeout_ms)
{
    const json_t *kind = json_object_get((json_t *)write_value, "kind");
    const json_t *requested = json_object_get((json_t *)write_value, "value");
    if (object_type != OBJECT_MULTI_STATE_OUTPUT &&
        object_type != OBJECT_MULTI_STATE_VALUE) return 1;
    if (json_is_string(kind) &&
        strcmp(json_string_value(kind), "null") == 0 &&
        json_is_null(requested)) {
        return avic_bacnet_multistate_present_value_in_range(
            object_type, write_value, NULL);
    }

    json_t *number_of_states = read_object_property(
        entry, object_type, object_instance, 74u, BACNET_ARRAY_ALL, timeout_ms);
    if (!number_of_states) return 0;
    int valid = avic_bacnet_multistate_present_value_in_range(
        object_type, write_value, number_of_states);
    json_decref(number_of_states);
    return valid;
}

/* Niagara Device Manager reads properties from the remote Device object. */
static json_t *read_discovery_property(
    const discovery_entry_t *entry,
    uint32_t property_id,
    BACNET_ARRAY_INDEX array_index,
    unsigned timeout_ms)
{
    if (!entry) return NULL;
    return read_object_property(entry, OBJECT_DEVICE, entry->device_instance,
        property_id, array_index, timeout_ms);
}

/* The pinned BACnet Stack is patched at its APDU boundary to advertise
 * segmented-response acceptance and reassemble segmented ComplexACKs. Learn
 * now follows Niagara's single segmented-response RPM first shot before
 * adaptive APDU groups and ReadProperty fallback. */


/* Exact BBacnetDiscoverJob.getDiscoveryPropIds() mapping from bacnet-wb.jar.
 * Every normal Learn object receives two properties: the type-specific one
 * below and Description (28). Unknown/default types use Present_Value (85). */
static void learn_discovery_property_ids(uint32_t object_type, uint32_t ids[2])
{
    switch (object_type) {
        case 8u:  ids[0] = 112u; break;
        case 9u:  ids[0] = 36u; break;
        case 10u: ids[0] = 42u; break;
        case 15u: ids[0] = 17u; break;
        case 16u: ids[0] = 92u; break;
        case 18u: ids[0] = 125u; break;
        case 20u:
        case 25u:
        case 27u: ids[0] = 141u; break;
        case 29u: ids[0] = 208u; break;
        default:  ids[0] = 85u; break;
    }
    ids[1] = 28u;
}

/* Niagara response-aware next-group sizing: APDU budget divided by the
 * larger of the largest property payload and 3x average object payload. */
static unsigned adaptive_rpm_group_size(
    unsigned negotiated_max_apdu, int object_name_only)
{
    return avic_bacnet_rpm_adaptive_group_size(
        negotiated_max_apdu,
        rpm_last_response_data_bytes,
        rpm_last_response_value_count,
        rpm_last_max_response_value_bytes,
        object_name_only ? 1u : 2u,
        BACNET_RPM_MAX_SPECS);
}

/* Generic Niagara ReadAccessSpec builder. Normal Learn uses the exact
 * BBacnetDiscoverJob.getDiscoveryPropIds() two-property mapping; the first
 * Learn phase uses the same transport with Object_Name only. */
static json_t *read_object_values_rpm_group(
    const discovery_entry_t *entry, const json_t *objects,
    unsigned first, unsigned count, unsigned timeout_ms, int property_mode)
{
    size_t object_count = json_array_size(objects);
    if (!entry || !json_is_array(objects) || count == 0u ||
        (property_mode == 2 && count != 1u) ||
        count > BACNET_RPM_MAX_SPECS || first > object_count ||
        count > object_count - first || entry->max_apdu == 0u ||
        entry->max_apdu > UINT16_MAX) return NULL;

    unsigned *property_counts =
        (unsigned *)calloc(count, sizeof(*property_counts));
    if (!property_counts) return NULL;
    size_t total_values = 0u;
    int valid = 1;
    for (unsigned i = 0; i < count; ++i) {
        json_t *object = json_array_get((json_t *)objects, first + i);
        json_t *type = object ? json_object_get(object, "object_type") : NULL;
        json_t *instance = object ? json_object_get(object, "object_instance") : NULL;
        if (!json_is_integer(type) || !json_is_integer(instance) ||
            json_integer_value(type) < 0 ||
            json_integer_value(type) >= MAX_BACNET_OBJECT_TYPE ||
            json_integer_value(instance) < 0 ||
            json_integer_value(instance) > BACNET_MAX_INSTANCE) {
            valid = 0;
            break;
        }
        property_counts[i] = (property_mode == 1 || property_mode == 2 || property_mode == 3) ? 1u : 2u;
        total_values += property_counts[i];
        if (total_values > BACNET_RPM_MAX_VALUES) {
            valid = 0;
            break;
        }
    }
    if (!valid || total_values == 0u) {
        free(property_counts);
        return NULL;
    }

    BACNET_READ_ACCESS_DATA *access =
        (BACNET_READ_ACCESS_DATA *)calloc(count, sizeof(*access));
    BACNET_PROPERTY_REFERENCE *properties =
        (BACNET_PROPERTY_REFERENCE *)calloc(total_values, sizeof(*properties));
    if (!access || !properties) {
        free(access);
        free(properties);
        free(property_counts);
        return NULL;
    }
    for (unsigned i = 0; i < rpm_expected_count; ++i) {
        if (rpm_expected[i].record) json_decref(rpm_expected[i].record);
        memset(&rpm_expected[i], 0, sizeof(rpm_expected[i]));
    }
    rpm_all_mode = property_mode == 2;
    rpm_all_saw_all = 0;
    rpm_all_object_type = 0u;
    rpm_all_object_instance = 0u;
    if (rpm_all_results) { json_decref(rpm_all_results); rpm_all_results = NULL; }
    if (rpm_all_mode) {
        json_t *first_object = json_array_get((json_t *)objects, first);
        rpm_all_object_type = (uint32_t)json_integer_value(
            json_object_get(first_object, "object_type"));
        rpm_all_object_instance = (uint32_t)json_integer_value(
            json_object_get(first_object, "object_instance"));
        rpm_all_results = json_array();
        if (!rpm_all_results) {
            free(properties); free(access); free(property_counts);
            rpm_all_mode = 0;
            return NULL;
        }
    }
    rpm_expected_count = rpm_all_mode ? 0u : (unsigned)total_values;
    rpm_result_count = 0u;
    rpm_next_expected_index = 0u;
    rpm_state = 0;
    rpm_invoke_id = 0u;
    rpm_device_instance = entry->device_instance;
    rpm_target = entry->source;
    rpm_error_class = rpm_error_code = rpm_abort_reason = rpm_reject_reason = 0u;
    rpm_last_state = 0;
    rpm_last_error_class = rpm_last_error_code = rpm_last_abort_reason = rpm_last_reject_reason = 0u;
    rpm_response_data_bytes = 0u;
    rpm_last_response_data_bytes = 0u;
    rpm_response_value_count = 0u;
    rpm_last_response_value_count = 0u;
    rpm_max_response_value_bytes = 0u;
    rpm_last_max_response_value_bytes = 0u;

    size_t property_offset = 0u;
    unsigned expected_offset = 0u;
    for (unsigned i = 0; i < count; ++i) {
        json_t *object = json_array_get((json_t *)objects, first + i);
        uint32_t object_type =
            (uint32_t)json_integer_value(json_object_get(object, "object_type"));
        uint32_t object_instance =
            (uint32_t)json_integer_value(json_object_get(object, "object_instance"));
        access[i].object_type = (BACNET_OBJECT_TYPE)object_type;
        access[i].object_instance = object_instance;
        access[i].listOfProperties = &properties[property_offset];
        access[i].next = i + 1u < count ? &access[i + 1u] : NULL;

        uint32_t learn_property_ids[2] = { 0u, 0u };
        if (property_mode == 1) {
            learn_property_ids[0] = (uint32_t)PROP_OBJECT_NAME;
        } else if (property_mode == 2) {
            learn_property_ids[0] = (uint32_t)PROP_ALL;
        } else if (property_mode == 3) {
            learn_property_ids[0] = (uint32_t)json_integer_value(
                json_object_get(object, "property_id"));
        } else {
            learn_discovery_property_ids(object_type, learn_property_ids);
        }
        unsigned emitted = 0u;
        for (unsigned j = 0; j < property_counts[i]; ++j) {
            uint32_t property_id = learn_property_ids[j];
            BACNET_PROPERTY_REFERENCE *property =
                &properties[property_offset + emitted];
            property->propertyIdentifier = property_id;
            uint32_t requested_array_index = property_mode == 3
                ? (uint32_t)json_integer_value(json_object_get(object, "array_index"))
                : BACNET_ARRAY_ALL;
            property->propertyArrayIndex = requested_array_index;
            property->value = NULL;
            property->next = emitted + 1u < property_counts[i]
                ? &properties[property_offset + emitted + 1u] : NULL;

            if (!rpm_all_mode) {
                rpm_expected[expected_offset].object_type = object_type;
                rpm_expected[expected_offset].object_instance = object_instance;
                rpm_expected[expected_offset].property_id = property_id;
                rpm_expected[expected_offset].array_index = requested_array_index;
                expected_offset++;
            }
            emitted++;
        }
        property_offset += property_counts[i];
    }

    uint8_t pdu[MAX_PDU] = { 0 };
    rpm_invoke_id = Send_Read_Property_Multiple_Request_Address(
        &rpm_target, (uint16_t)entry->max_apdu, pdu, sizeof(pdu), access);
    free(properties);
    free(access);
    free(property_counts);
    if (!rpm_invoke_id) {
        rpm_expected_count = 0u;
        rpm_all_mode = 0;
        rpm_all_saw_all = 0;
        if (rpm_all_results) {
            json_decref(rpm_all_results);
            rpm_all_results = NULL;
        }
        return NULL;
    }

    uint64_t start_ms = 0u, previous_ms = 0u, now_ms = 0u;
    uint64_t maintenance_ms = 0u;
    if (!monotonic_milliseconds(&start_ms)) {
        rpm_state = -6;
    } else {
        previous_ms = start_ms;
        while (rpm_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                rpm_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= (uint64_t)timeout_ms) break;
            uint64_t remaining = (uint64_t)timeout_ms - elapsed;
            uint16_t receive_timeout =
                (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = { 0 };
            uint8_t rx[MAX_MPDU] = { 0 };
            uint16_t received =
                worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0) dispatch_bacnet_network_npdu(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                rpm_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds(
                (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                worker_datalink_maintenance_timer();
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(rpm_invoke_id) && rpm_state == 0)
                rpm_state = -5;
        }
    }

    rpm_last_response_data_bytes = rpm_response_data_bytes;
    rpm_last_response_value_count = rpm_response_value_count;
    rpm_last_max_response_value_bytes = rpm_max_response_value_bytes;
    json_t *result = NULL;
    if (rpm_all_mode) {
        if (rpm_state == 1 && rpm_result_count > 0u && !rpm_all_saw_all) {
            result = rpm_all_results;
            rpm_all_results = NULL;
        }
    } else if (rpm_state == 1 && rpm_result_count == rpm_expected_count) {
        result = json_array();
        if (result) {
            for (unsigned i = 0; i < rpm_expected_count; ++i) {
                if (!rpm_expected[i].seen || !rpm_expected[i].record ||
                    json_array_append(result, rpm_expected[i].record) != 0) {
                    json_decref(result);
                    result = NULL;
                    break;
                }
            }
        }
    }
    rpm_last_state = rpm_state;
    rpm_last_error_class = rpm_error_class;
    rpm_last_error_code = rpm_error_code;
    rpm_last_abort_reason = rpm_abort_reason;
    rpm_last_reject_reason = rpm_reject_reason;
    if (rpm_invoke_id && !tsm_invoke_id_free(rpm_invoke_id))
        tsm_free_invoke_id(rpm_invoke_id);
    rpm_invoke_id = 0u;
    rpm_state = 0;
    for (unsigned i = 0; i < rpm_expected_count; ++i) {
        if (rpm_expected[i].record) json_decref(rpm_expected[i].record);
        memset(&rpm_expected[i], 0, sizeof(rpm_expected[i]));
    }
    rpm_expected_count = 0u;
    rpm_result_count = 0u;
    rpm_next_expected_index = 0u;
    rpm_all_mode = 0;
    rpm_all_saw_all = 0;
    if (rpm_all_results) { json_decref(rpm_all_results); rpm_all_results = NULL; }
    return result;
}

static json_t *read_object_all_properties_rpm(
    const discovery_entry_t *entry, uint32_t object_type,
    uint32_t object_instance, unsigned timeout_ms)
{
    json_t *objects = json_array();
    json_t *object = json_pack("{s:i,s:I}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance);
    if (!objects || !object || json_array_append(objects, object) != 0) {
        if (objects) json_decref(objects);
        if (object) json_decref(object);
        return NULL;
    }
    json_decref(object);
    json_t *result = read_object_values_rpm_group(
        entry, objects, 0u, 1u, timeout_ms, 2);
    json_decref(objects);
    return result;
}

static json_t *normalize_learn_rpm_property_statuses(json_t *records)
{
    if (!json_is_array(records)) return records;
    for (size_t i = 0; i < json_array_size(records); ++i) {
        json_t *record = json_array_get(records, i);
        json_t *status_value = record ? json_object_get(record, "status") : NULL;
        if (!json_is_string(status_value)) continue;
        const char *status = json_string_value(status_value);
        if (!status || strcmp(status, "success") == 0 ||
            strcmp(status, "read_error") == 0) continue;
        json_t *normalized_status = json_string("read_error");
        if (!normalized_status) {
            json_decref(records);
            return NULL;
        }
        if (json_object_set(record, "failure_kind", status_value) != 0) {
            json_decref(normalized_status);
            json_decref(records);
            return NULL;
        }
        if (json_object_set_new(record, "status", normalized_status) != 0) {
            json_decref(records);
            return NULL;
        }
    }
    return records;
}

static json_t *read_object_name_rpm_group(
    const discovery_entry_t *entry, const json_t *objects,
    unsigned first, unsigned count, unsigned timeout_ms)
{
    return normalize_learn_rpm_property_statuses(read_object_values_rpm_group(
        entry, objects, first, count, timeout_ms, 1));
}

static json_t *read_object_properties_rpm_group(
    const discovery_entry_t *entry, const json_t *objects,
    unsigned first, unsigned count, unsigned timeout_ms)
{
    return normalize_learn_rpm_property_statuses(read_object_values_rpm_group(
        entry, objects, first, count, timeout_ms, 0));
}

static int append_object_name_read_property(
    json_t *names, const discovery_entry_t *entry, const json_t *object,
    unsigned timeout_ms)
{
    json_t *type = json_object_get((json_t *)object, "object_type");
    json_t *instance = json_object_get((json_t *)object, "object_instance");
    if (!json_is_integer(type) || !json_is_integer(instance)) return 0;
    json_t *value = read_object_property(entry,
        (uint32_t)json_integer_value(type),
        (uint32_t)json_integer_value(instance),
        PROP_OBJECT_NAME, BACNET_ARRAY_ALL, timeout_ms);
    json_t *record = json_pack("{s:O,s:i,s:I,s:s}",
        "object", (json_t *)object,
        "property_id", (int)PROP_OBJECT_NAME,
        "array_index", (json_int_t)BACNET_ARRAY_ALL,
        "status", value ? "success" : "read_error");
    if (record && value) {
        if (json_object_set_new(record, "typed_value", value) != 0) {
            json_decref(record);
            return 0;
        }
    } else if (value) {
        json_decref(value);
    }
    if (!record || json_array_append_new(names, record) != 0) {
        if (record) json_decref(record);
        return 0;
    }
    return 1;
}

static json_t *read_object_names(
    const discovery_entry_t *entry, const json_t *objects,
    int rpm_supported, int segmentation_transmit_supported,
    unsigned local_max_apdu, unsigned timeout_ms, const char **strategy)
{
    if (strategy) *strategy = "unavailable";
    size_t object_count = json_array_size(objects);
    if (!entry || !json_is_array(objects) ||
        object_count > BACNET_RPM_MAX_SPECS) return NULL;
    json_t *names = json_array();
    if (!names) return NULL;
    if (object_count == 0u) return names;

    if (!rpm_supported) {
        if (strategy) *strategy = "individual_read_property";
        for (size_t i = 0; i < object_count; ++i) {
            if (!append_object_name_read_property(
                    names, entry, json_array_get((json_t *)objects, i), timeout_ms)) {
                json_decref(names);
                return NULL;
            }
        }
        return names;
    }

    /* The Niagara first-shot is segmented. The pinned upstream client helper
     * advertises segmented-response acceptance and reassembles segmented ComplexACKs before the RPM decoder. */
    if (segmentation_transmit_supported) {
        json_t *single = read_object_name_rpm_group(
            entry, objects, 0u, (unsigned)object_count, timeout_ms);
        if (single) {
            if (strategy) *strategy = "rpm_single_segmented";
            json_decref(names);
            return single;
        }
    }

    if (strategy) *strategy = "rpm_apdu_groups";
    unsigned negotiated = local_max_apdu < entry->max_apdu
        ? local_max_apdu : entry->max_apdu;
    unsigned group_size = negotiated / 50u;
    if (group_size == 0u) group_size = 1u;
    unsigned offset = 0u;
    while (offset < object_count) {
        unsigned current = group_size;
        if (current > object_count - offset)
            current = (unsigned)object_count - offset;
        json_t *group = NULL;
        for (;;) {
            group = read_object_name_rpm_group(
                entry, objects, offset, current, timeout_ms);
            if (group) break;
            if (current > 4u) {
                current /= 2u;
                if (current == 0u) current = 1u;
                continue;
            }
            if (strategy) *strategy = "rpm_groups_with_individual_fallback";
            for (unsigned i = 0; i < current; ++i) {
                if (!append_object_name_read_property(names, entry,
                        json_array_get((json_t *)objects, offset + i), timeout_ms)) {
                    json_decref(names);
                    return NULL;
                }
            }
            break;
        }
        if (group) {
            for (size_t i = 0; i < json_array_size(group); ++i) {
                if (json_array_append(names, json_array_get(group, i)) != 0) {
                    json_decref(group);
                    json_decref(names);
                    return NULL;
                }
            }
            json_decref(group);
        }
        offset += current;
        group_size = adaptive_rpm_group_size(negotiated, 1);
    }
    return names;
}



static int append_object_learn_properties_read_property(
    json_t *values, const discovery_entry_t *entry,
    const json_t *object, unsigned timeout_ms)
{
    json_t *type = json_object_get((json_t *)object, "object_type");
    json_t *instance = json_object_get((json_t *)object, "object_instance");
    if (!json_is_integer(type) || !json_is_integer(instance)) return 0;
    uint32_t object_type = (uint32_t)json_integer_value(type);
    uint32_t object_instance = (uint32_t)json_integer_value(instance);
    uint32_t property_ids[2];
    learn_discovery_property_ids(object_type, property_ids);

    for (size_t i = 0; i < 2u; ++i) {
        uint32_t property_id = property_ids[i];
        json_t *value = read_object_property(entry, object_type,
            object_instance, property_id, BACNET_ARRAY_ALL, timeout_ms);
        json_t *record = json_pack("{s:O,s:i,s:I,s:s}",
            "object", (json_t *)object,
            "property_id", (int)property_id,
            "array_index", (json_int_t)BACNET_ARRAY_ALL,
            "status", value ? "success" : "read_error");
        if (record && value) {
            if (json_object_set_new(record, "typed_value", value) != 0) {
                json_decref(record);
                return 0;
            }
        } else if (value) {
            json_decref(value);
        }
        if (!record || json_array_append_new(values, record) != 0) {
            if (record) json_decref(record);
            return 0;
        }
    }
    return 1;
}

static json_t *read_learn_discovery_properties(
    const discovery_entry_t *entry, const json_t *objects,
    int rpm_supported, int segmentation_transmit_supported,
    unsigned local_max_apdu, unsigned timeout_ms, const char **strategy)
{
    if (strategy) *strategy = "unavailable";
    size_t object_count = json_array_size(objects);
    if (!entry || !json_is_array(objects) ||
        object_count > BACNET_RPM_MAX_SPECS) return NULL;

    json_t *values = json_array();
    if (!values) return NULL;
    if (object_count == 0u) return values;
    if (!rpm_supported) {
        if (strategy) *strategy = "individual_read_property";
        for (size_t i = 0; i < object_count; ++i) {
            if (!append_object_learn_properties_read_property(
                    values, entry, json_array_get((json_t *)objects, i), timeout_ms)) {
                json_decref(values);
                return NULL;
            }
        }
        return values;
    }

    if (segmentation_transmit_supported) {
        json_t *single = read_object_properties_rpm_group(
            entry, objects, 0u, (unsigned)object_count, timeout_ms);
        if (single) {
            if (strategy) *strategy = "rpm_single_segmented";
            json_decref(values);
            return single;
        }
    }

    if (strategy) *strategy = "rpm_apdu_groups";
    unsigned negotiated = local_max_apdu < entry->max_apdu
        ? local_max_apdu : entry->max_apdu;
    unsigned group_size = negotiated / 50u;
    if (group_size == 0u) group_size = 1u;
    unsigned offset = 0u;
    while (offset < object_count) {
        unsigned current = group_size;
        if (current > object_count - offset)
            current = (unsigned)object_count - offset;
        json_t *group = NULL;
        for (;;) {
            group = read_object_properties_rpm_group(
                entry, objects, offset, current, timeout_ms);
            if (group) break;
            if (current > 4u) {
                current /= 2u;
                if (current == 0u) current = 1u;
                continue;
            }
            if (strategy) *strategy = "rpm_groups_with_individual_fallback";
            for (unsigned i = 0; i < current; ++i) {
                if (!append_object_learn_properties_read_property(
                        values, entry, json_array_get((json_t *)objects, offset + i),
                        timeout_ms)) {
                    json_decref(values);
                    return NULL;
                }
            }
            break;
        }
        if (group) {
            for (size_t i = 0; i < json_array_size(group); ++i) {
                if (json_array_append(values, json_array_get(group, i)) != 0) {
                    json_decref(group);
                    json_decref(values);
                    return NULL;
                }
            }
            json_decref(group);
        }
        offset += current;
        group_size = adaptive_rpm_group_size(negotiated, 0);
    }
    return values;
}

static int add_discovery_evidence(
    json_t *evidence,
    const char *id,
    const char *field,
    const char *source,
    const json_t *typed_value)
{
    if (!evidence || !id || !field || !source || !json_is_object(typed_value)) {
        return 0;
    }
    json_t *value = json_object_get((json_t *)typed_value, "value");
    char *serialized = NULL;
    const char *text_value = NULL;
    if (json_is_string(value)) {
        text_value = json_string_value(value);
    } else {
        serialized = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
        text_value = serialized;
    }
    if (!value || json_is_null(value) || !text_value || !*text_value) {
        free(serialized);
        return 1; /* A successful read with an empty value is not identity evidence. */
    }
    char evidence_id[96];
    int written = snprintf(evidence_id, sizeof(evidence_id), "bacnet.%s.%s", id, source);
    if (written < 0 || (size_t)written >= sizeof(evidence_id)) {
        free(serialized);
        return 0;
    }
    json_t *item = json_pack("{s:s,s:s,s:s,s:s}",
        "id", evidence_id, "field", field, "value", text_value, "source", source);
    free(serialized);
    if (!item) return 0;
    int ok = json_array_append_new(evidence, item) == 0;
    return ok;
}

static json_t *discover_device_properties(
    const discovery_entry_t *entry,
    unsigned timeout_ms)
{
    static const struct {
        const char *key;
        uint32_t property_id;
        BACNET_ARRAY_INDEX array_index;
    } requested[] = {
        { "object_name", 77u, BACNET_ARRAY_ALL },
        { "object_list_count", 76u, 0u },
        { "protocol_services_supported", 97u, BACNET_ARRAY_ALL },
        { "vendor_name", 121u, BACNET_ARRAY_ALL },
        { "model_name", 70u, BACNET_ARRAY_ALL },
        { "firmware_revision", 44u, BACNET_ARRAY_ALL },
        { "application_software_version", 12u, BACNET_ARRAY_ALL }
    };
    json_t *properties = json_object();
    if (!properties) return NULL;
    for (size_t i = 0; i < sizeof(requested) / sizeof(requested[0]); ++i) {
        json_t *value = read_discovery_property(
            entry, requested[i].property_id, requested[i].array_index, timeout_ms);
        if (value) {
            if (json_object_set_new(properties, requested[i].key, value) != 0) {
                json_decref(properties);
                return NULL;
            }
        }
    }
    return properties;
}

static json_t *make_bacnet_discovery_observation(
    const worker_t *w,
    const discovery_entry_t *entry,
    const char *protocol_address,
    uint64_t observed_at_unix_ms,
    const json_t *properties)
{
    char observation_id[37];
    char vendor_value[16];
    if (!make_uuid(observation_id)) return NULL;
    int vendor_length = snprintf(vendor_value, sizeof(vendor_value), "%u",
        (unsigned)entry->vendor_id);
    if (vendor_length < 0 || (size_t)vendor_length >= sizeof(vendor_value)) return NULL;

    json_t *observation = json_object();
    json_t *evidence = json_array();
    json_t *vendor_evidence = json_object();
    if (!observation || !evidence || !vendor_evidence) {
        if (observation) json_decref(observation);
        if (evidence) json_decref(evidence);
        if (vendor_evidence) json_decref(vendor_evidence);
        return NULL;
    }

    int ok =
        json_object_set_new(vendor_evidence, "id", json_string("bacnet.vendor_id")) == 0
        && json_object_set_new(vendor_evidence, "field",
            json_string("vendor_identifier")) == 0
        && json_object_set_new(vendor_evidence, "value", json_string(vendor_value)) == 0
        && json_object_set_new(vendor_evidence, "source",
            json_string("bacnet.i_am")) == 0;
    if (ok) ok = json_array_append(evidence, vendor_evidence) == 0;
    json_decref(vendor_evidence);

    static const struct {
        const char *key;
        const char *id;
        const char *field;
    } evidence_fields[] = {
        { "object_name", "object_name", "object_name" },
        { "object_list_count", "object_list_count", "object_list_count" },
        { "protocol_services_supported", "protocol_services_supported", "protocol_services_supported" },
        { "vendor_name", "vendor_name", "manufacturer" },
        { "model_name", "model_name", "model" },
        { "firmware_revision", "firmware_revision", "firmware" },
        { "application_software_version", "application_software_version", "application_software_version" }
    };
    for (size_t i = 0; ok && properties &&
         i < sizeof(evidence_fields) / sizeof(evidence_fields[0]); ++i) {
        json_t *typed_value = json_object_get((json_t *)properties, evidence_fields[i].key);
        if (typed_value) {
            ok = add_discovery_evidence(evidence, evidence_fields[i].id,
                evidence_fields[i].field, "bacnet.read_property", typed_value);
        }
    }
    json_t *object_name = properties
        ? json_object_get((json_t *)properties, "object_name") : NULL;
    json_t *character_set = object_name
        ? json_object_get(object_name, "character_set") : NULL;
    if (ok && json_is_integer(character_set)) {
        char charset_value[16];
        int n = snprintf(charset_value, sizeof(charset_value), "%lld",
            (long long)json_integer_value(character_set));
        if (n < 0 || (size_t)n >= sizeof(charset_value)) {
            ok = 0;
        } else {
            json_t *charset_typed = json_pack("{s:s,s:s}",
                "value_type", "unsigned", "value", charset_value);
            if (!charset_typed) ok = 0;
            else {
                ok = add_discovery_evidence(evidence, "object_name_character_set",
                    "character_set", "bacnet.read_property", charset_typed);
                json_decref(charset_typed);
            }
        }
    }

    if (ok) {
        ok =
            json_object_set_new(observation, "id", json_string(observation_id)) == 0
            && json_object_set_new(observation, "source_driver_id",
                json_string(w->driver_instance_id)) == 0
            && json_object_set_new(observation, "protocol", json_string("bacnet")) == 0
            && json_object_set_new(observation, "protocol_address",
                json_string(protocol_address)) == 0
            && json_object_set_new(observation, "observed_at_unix_ms",
                json_integer((json_int_t)observed_at_unix_ms)) == 0
            && json_object_set_new(observation, "confidence_basis_points",
                json_integer(entry->address_conflict ? 2500 : 9000)) == 0
            && json_object_set(observation, "identity_evidence", evidence) == 0;
    }
    json_decref(evidence);
    if (!ok) {
        json_decref(observation);
        return NULL;
    }
    return observation;
}


static void who_has_i_have_handler(
    uint8_t *service_request, uint16_t service_len, BACNET_ADDRESS *src)
{
    BACNET_I_HAVE_DATA response = { 0 };
    who_has_i_have_received++;
    if (!who_has_active) {
        who_has_i_have_rejected_source++;
        return;
    }
    if (!avic_bacnet_source_address_is_unicast(src)) {
        who_has_i_have_rejected_source++;
        return;
    }
    if (ihave_decode_service_request(service_request, service_len, &response) <= 0) {
        who_has_i_have_decode_errors++;
        return;
    }
    if (response.device_id.type != OBJECT_DEVICE ||
        response.device_id.instance > BACNET_MAX_INSTANCE ||
        (who_has_low >= 0 && response.device_id.instance < (uint32_t)who_has_low) ||
        (who_has_high >= 0 && response.device_id.instance > (uint32_t)who_has_high)) {
        who_has_i_have_rejected_device++;
        return;
    }
    if ((int)response.object_id.type < 0 ||
        response.object_id.type > BACNET_MAX_OBJECT ||
        response.object_id.instance > BACNET_MAX_INSTANCE ||
        (!who_has_filter_by_name &&
            (response.object_id.type != who_has_expected_object.type ||
             response.object_id.instance != who_has_expected_object.instance))) {
        who_has_i_have_rejected_object++;
        return;
    }
    char object_name[256] = { 0 };
    char *utf8_name = characterstring_utf8_strdup(&response.object_name);
    if (!utf8_name) {
        who_has_i_have_invalid_name++;
        return;
    }
    size_t object_name_length = strlen(utf8_name);
    if (object_name_length == 0u || object_name_length >= sizeof(object_name)) {
        free(utf8_name);
        who_has_i_have_invalid_name++;
        return;
    }
    memcpy(object_name, utf8_name, object_name_length + 1u);
    free(utf8_name);
    if (who_has_filter_by_name && strcmp(object_name, who_has_expected_name) != 0) {
        who_has_i_have_rejected_name++;
        return;
    }
    for (size_t i = 0; i < object_name_length; ++i) {
        unsigned char ch = (unsigned char)object_name[i];
        if (ch < 0x20u || ch == 0x7fu) {
            who_has_i_have_invalid_name++;
            return;
        }
    }
    for (unsigned i = 0; i < who_has_count; ++i) {
        const who_has_entry_t *entry = &who_has_entries[i];
        if (entry->device_instance == response.device_id.instance &&
            entry->object_type == (uint32_t)response.object_id.type &&
            entry->object_instance == response.object_id.instance &&
            same_bacnet_source(&entry->source, src) &&
            strcmp(entry->object_name, object_name) == 0) {
            return;
        }
    }
    if (who_has_count >= BACNET_WHO_HAS_MAX_RESULTS) {
        who_has_overflow = 1;
        return;
    }
    who_has_entry_t *entry = &who_has_entries[who_has_count++];
    memset(entry, 0, sizeof(*entry));
    entry->device_instance = response.device_id.instance;
    entry->object_type = (uint32_t)response.object_id.type;
    entry->object_instance = response.object_id.instance;
    entry->source = *src;
    memcpy(entry->object_name, object_name, object_name_length + 1u);
}

static int valid_who_has_keys(json_t *payload)
{
    static const char *const allowed[] = {
        "object_identifier", "object_name", "low_device_instance",
        "high_device_instance", "response_window_ms"
    };
    return object_has_only_keys(
        payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int worker_send_whohas_all_ports(
    worker_t *worker, int32_t low_limit, int32_t high_limit,
    const BACNET_OBJECT_ID *object_id, const char *object_name);

static json_t *do_who_has(
    worker_t *worker, json_t *payload, const char **kind)
{
    json_t *identifier = json_object_get(payload, "object_identifier");
    json_t *name_value = json_object_get(payload, "object_name");
    json_t *low_value = json_object_get(payload, "low_device_instance");
    json_t *high_value = json_object_get(payload, "high_device_instance");
    json_t *window_value = json_object_get(payload, "response_window_ms");
    json_int_t low = -1, high = -1, window = 0;
    int low_missing = !low_value || json_is_null(low_value);
    int high_missing = !high_value || json_is_null(high_value);
    int has_range = json_is_integer(low_value) && json_is_integer(high_value);
    int has_name = json_is_string(name_value);
    int has_identifier = json_is_object(identifier);
    if (!valid_who_has_keys(payload) ||
        has_name == has_identifier ||
        !json_is_integer(window_value) ||
        (low_missing != high_missing) ||
        (!low_missing && !has_range) ||
        (has_range && (json_integer_value(low_value) < 0 ||
            json_integer_value(low_value) > BACNET_MAX_INSTANCE ||
            json_integer_value(high_value) < json_integer_value(low_value) ||
            json_integer_value(high_value) > BACNET_MAX_INSTANCE)) ||
        json_integer_value(window_value) < 100 ||
        json_integer_value(window_value) > 30000) {
        *kind = "who_has_error";
        return error_payload("INVALID_WHO_HAS",
            "Expected one object selector, paired optional device range and response_window_ms 100..30000");
    }
    window = json_integer_value(window_value);
    if (has_range) {
        low = json_integer_value(low_value);
        high = json_integer_value(high_value);
    }
    BACNET_OBJECT_ID object_id = { 0 };
    const char *object_name = NULL;
    if (has_identifier) {
        json_t *type_value = json_object_get(identifier, "object_type");
        json_t *instance_value = json_object_get(identifier, "object_instance");
        if (json_object_size(identifier) != 2u ||
            !json_is_integer(type_value) || !json_is_integer(instance_value) ||
            json_integer_value(type_value) < 0 ||
            json_integer_value(type_value) > BACNET_MAX_OBJECT ||
            json_integer_value(instance_value) < 0 ||
            json_integer_value(instance_value) > BACNET_MAX_INSTANCE) {
            *kind = "who_has_error";
            return error_payload("INVALID_WHO_HAS_OBJECT",
                "Object Identifier requires object_type 0..1023 and object_instance 0..4194303");
        }
        object_id.type = (BACNET_OBJECT_TYPE)json_integer_value(type_value);
        object_id.instance = (uint32_t)json_integer_value(instance_value);
    } else {
        object_name = json_string_value(name_value);
        size_t name_length = json_string_length(name_value);
        if (!object_name || name_length == 0u || name_length > 255u ||
            strlen(object_name) != name_length) {
            *kind = "who_has_error";
            return error_payload("INVALID_WHO_HAS_NAME",
                "Object Name must contain 1..255 bytes and no embedded NUL");
        }
        for (size_t i = 0; i < name_length; ++i) {
            unsigned char ch = (unsigned char)object_name[i];
            if (ch < 0x20u || ch == 0x7fu) {
                *kind = "who_has_error";
                return error_payload("INVALID_WHO_HAS_NAME",
                    "Object Name cannot contain control characters");
            }
        }
    }

    memset(who_has_entries, 0, sizeof(who_has_entries));
    who_has_count = 0u;
    who_has_overflow = 0;
    who_has_i_have_received = 0u;
    who_has_i_have_rejected_source = 0u;
    who_has_i_have_decode_errors = 0u;
    who_has_i_have_rejected_device = 0u;
    who_has_i_have_rejected_object = 0u;
    who_has_i_have_rejected_name = 0u;
    who_has_i_have_invalid_name = 0u;
    who_has_active = 0;
    who_has_low = (int32_t)low;
    who_has_high = (int32_t)high;
    who_has_filter_by_name = !has_identifier;
    memset(&who_has_expected_object, 0, sizeof(who_has_expected_object));
    memset(who_has_expected_name, 0, sizeof(who_has_expected_name));
    if (has_identifier) {
        who_has_expected_object = object_id;
    } else {
        memcpy(who_has_expected_name, object_name, strlen(object_name) + 1u);
    }

    uint64_t start_ms = 0u, previous_ms = 0u, now_ms = 0u;
    uint64_t maintenance_ms = 0u;
    if (!monotonic_milliseconds(&start_ms)) {
        *kind = "who_has_error";
        return error_payload("MONOTONIC_CLOCK_FAILED",
            "Unable to read monotonic clock");
    }
    previous_ms = start_ms;
    who_has_active = 1;
    if (!worker_send_whohas_all_ports(
            worker, (int32_t)low, (int32_t)high,
            has_identifier ? &object_id : NULL,
            has_identifier ? NULL : object_name)) {
        who_has_active = 0;
        *kind = "who_has_error";
        return error_payload("WHO_HAS_SEND_FAILED",
            "Who-Has could not be sent on the configured BACnet Network Layer ports");
    }
    while (!who_has_overflow) {
        if (!monotonic_milliseconds(&now_ms) ||
            now_ms < start_ms || now_ms < previous_ms) {
            who_has_active = 0;
            *kind = "who_has_error";
            return error_payload("MONOTONIC_CLOCK_FAILED",
                "Monotonic clock became unavailable or moved backwards");
        }
        uint64_t elapsed = now_ms - start_ms;
        if (elapsed >= (uint64_t)window) break;
        uint64_t remaining = (uint64_t)window - elapsed;
        uint16_t receive_timeout =
            (uint16_t)(remaining < 100u ? remaining : 100u);
        BACNET_ADDRESS source = { 0 };
        uint8_t rx[MAX_MPDU] = { 0 };
        uint16_t received =
            worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
        if (received > 0u) dispatch_bacnet_network_npdu(&source, rx, received);
        if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
            who_has_active = 0;
            *kind = "who_has_error";
            return error_payload("MONOTONIC_CLOCK_FAILED",
                "Monotonic clock became unavailable or moved backwards");
        }
        uint64_t delta_ms = now_ms - previous_ms;
        tsm_timer_milliseconds(
            (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
        avic_bacnet_cov_transport_tick();
        maintenance_ms += delta_ms;
        while (maintenance_ms >= 1000u) {
            worker_datalink_maintenance_timer();
            maintenance_ms -= 1000u;
        }
        previous_ms = now_ms;
    }
    who_has_active = 0;

    json_t *results = json_array();
    if (!results) {
        *kind = "who_has_error";
        return error_payload("OUT_OF_MEMORY",
            "Unable to allocate Who-Has response collection");
    }
    for (unsigned i = 0; i < who_has_count; ++i) {
        const who_has_entry_t *entry = &who_has_entries[i];
        char mac_hex[MAX_MAC_LEN * 2u + 1u] = { 0 };
        char adr_hex[MAX_MAC_LEN * 2u + 1u] = { 0 };
        for (unsigned j = 0; j < entry->source.mac_len; ++j) {
            snprintf(mac_hex + j * 2u, sizeof(mac_hex) - j * 2u,
                "%02X", entry->source.mac[j]);
        }
        for (unsigned j = 0; j < entry->source.len; ++j) {
            snprintf(adr_hex + j * 2u, sizeof(adr_hex) - j * 2u,
                "%02X", entry->source.adr[j]);
        }
        char source_address[96] = { 0 };
        if (entry->source.net != 0u && entry->source.len != 0u) {
            (void)snprintf(source_address, sizeof(source_address),
                "network:%u/mac:%s", (unsigned)entry->source.net, adr_hex);
        } else if (entry->source.mac_len == 6u) {
            unsigned source_port =
                ((unsigned)entry->source.mac[4] << 8) | entry->source.mac[5];
            (void)snprintf(source_address, sizeof(source_address),
                "%u.%u.%u.%u:%u",
                (unsigned)entry->source.mac[0], (unsigned)entry->source.mac[1],
                (unsigned)entry->source.mac[2], (unsigned)entry->source.mac[3],
                source_port);
        } else {
            (void)snprintf(source_address, sizeof(source_address),
                "network:%u/mac:%s", (unsigned)entry->source.net, mac_hex);
        }
        json_t *row = json_pack(
            "{s:i,s:i,s:i,s:s,s:i,s:s,s:i,s:s,s:s}",
            "device_instance", (int)entry->device_instance,
            "object_type", (int)entry->object_type,
            "object_instance", (int)entry->object_instance,
            "object_name", entry->object_name,
            "source_network", (int)entry->source.net,
            "source_mac_hex", mac_hex,
            "source_mac_length", (int)entry->source.mac_len,
            "source_address_hex", adr_hex,
            "source_address", source_address);
        if (!row || json_array_append(results, row) != 0) {
            if (row) json_decref(row);
            json_decref(results);
            *kind = "who_has_error";
            return error_payload("OUT_OF_MEMORY",
                "Unable to encode bounded Who-Has response collection");
        }
        json_decref(row);
    }
    *kind = "who_has_result";
    json_t *result = json_pack(
        "{s:O,s:b,s:i,s:i,s:i,s:i,s:i,s:i,s:i,s:i}",
        "results", results,
        "truncated", who_has_overflow != 0,
        "response_window_ms", (int)window,
        "i_have_frames_seen", (int)who_has_i_have_received,
        "i_have_rejected_source", (int)who_has_i_have_rejected_source,
        "i_have_decode_errors", (int)who_has_i_have_decode_errors,
        "i_have_rejected_device", (int)who_has_i_have_rejected_device,
        "i_have_rejected_object", (int)who_has_i_have_rejected_object,
        "i_have_rejected_name", (int)who_has_i_have_rejected_name,
        "i_have_invalid_name", (int)who_has_i_have_invalid_name);
    json_decref(results);
    if (!result) {
        *kind = "who_has_error";
        return error_payload("OUT_OF_MEMORY",
            "Unable to encode Who-Has result");
    }
    return result;
}

static int worker_send_whois_all_ports(
    worker_t *worker, uint32_t low_limit, uint32_t high_limit)
{
    uint8_t apdu[MAX_APDU];
    BACNET_NPDU_DATA npdu_data = { 0 };
    int apdu_length;
    if (worker == NULL || low_limit > high_limit ||
        high_limit > BACNET_MAX_INSTANCE)
        return 0;
    apdu_length = whois_encode_apdu(
        apdu, (int32_t)low_limit, (int32_t)high_limit);
    if (apdu_length <= 0 || (size_t)apdu_length > sizeof(apdu))
        return 0;
    npdu_encode_npdu_data(&npdu_data, false, MESSAGE_PRIORITY_NORMAL);
    return avic_bacnet_network_layer_send_local_broadcast_all_ports(
        &worker->network_layer, &npdu_data, apdu,
        (unsigned)apdu_length) > 0;
}

static int worker_send_whohas_all_ports(
    worker_t *worker, int32_t low_limit, int32_t high_limit,
    const BACNET_OBJECT_ID *object_id, const char *object_name)
{
    uint8_t apdu[MAX_APDU];
    BACNET_WHO_HAS_DATA request = { 0 };
    BACNET_NPDU_DATA npdu_data = { 0 };
    int apdu_length;
    if (worker == NULL || low_limit < -1 || high_limit < -1 ||
        (low_limit >= 0 && high_limit >= 0 && low_limit > high_limit) ||
        ((object_id == NULL) == (object_name == NULL)))
        return 0;
    request.low_limit = low_limit;
    request.high_limit = high_limit;
    if (object_id != NULL) {
        request.is_object_name = false;
        request.object.identifier = *object_id;
    } else {
        request.is_object_name = true;
        if (!characterstring_init_ansi(&request.object.name, object_name))
            return 0;
    }
    apdu_length = whohas_encode_apdu(apdu, &request);
    if (apdu_length <= 0 || (size_t)apdu_length > sizeof(apdu))
        return 0;
    npdu_encode_npdu_data(&npdu_data, false, MESSAGE_PRIORITY_NORMAL);
    return avic_bacnet_network_layer_send_local_broadcast_all_ports(
        &worker->network_layer, &npdu_data, apdu,
        (unsigned)apdu_length) > 0;
}

static json_t *do_discover(worker_t *w, json_t *p, const char **kind) {
    json_int_t low, high, timeout, maximum;
    if (!valid_bacnet_discover_keys(p) ||
        !intval(p, "low_device_instance", &low) ||
        !intval(p, "high_device_instance", &high) ||
        !intval(p, "timeout_ms", &timeout) ||
        !intval(p, "max_devices", &maximum) ||
        low < 0 || high < low || high > BACNET_MAX_INSTANCE ||
        timeout < 100 || timeout > 10000 ||
        maximum < 1 || maximum > (json_int_t)BACNET_DISCOVERY_MAX) {
        *kind = "discover_error";
        return error_payload("INVALID_DISCOVERY",
            "Expected bounded device-instance range, timeout_ms 100..10000 and max_devices 1..128");
    }

    memset(discovery_entries, 0, sizeof(discovery_entries));
    discovery_count = 0;
    discovery_limit = (unsigned)maximum;
    discovery_low = (uint32_t)low;
    discovery_high = (uint32_t)high;
    discovery_overflow = 0;
    if (!worker_send_whois_all_ports(w, (uint32_t)low, (uint32_t)high)) {
        *kind = "discover_error";
        return error_payload("DISCOVERY_SEND_FAILED",
            "Who-Is could not be sent on the configured BACnet Network Layer ports");
    }

    uint64_t start_ms = 0, previous_ms = 0, now_ms = 0;
    uint64_t maintenance_ms = 0;
    unsigned elapsed_ms = 0;
    if (!monotonic_milliseconds(&start_ms)) {
        *kind = "discover_error";
        return error_payload("MONOTONIC_CLOCK_FAILED", "Unable to read monotonic clock");
    }
    previous_ms = start_ms;
    while (!discovery_overflow) {
        if (!monotonic_milliseconds(&now_ms) || now_ms < start_ms || now_ms < previous_ms) {
            *kind = "discover_error";
            return error_payload("MONOTONIC_CLOCK_FAILED", "Monotonic clock became unavailable or moved backwards");
        }
        uint64_t elapsed = now_ms - start_ms;
        if (elapsed >= (uint64_t)timeout) break;
        uint64_t remaining = (uint64_t)timeout - elapsed;
        uint16_t receive_timeout = (uint16_t)(remaining < 100u ? remaining : 100u);
        BACNET_ADDRESS source = {0};
        uint8_t rx[MAX_MPDU] = {0};
        uint16_t n = worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
        if (n > 0) dispatch_bacnet_network_npdu(&source, rx, n);
        if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
            *kind = "discover_error";
            return error_payload("MONOTONIC_CLOCK_FAILED", "Monotonic clock became unavailable or moved backwards");
        }
        uint64_t delta_ms = now_ms - previous_ms;
        tsm_timer_milliseconds((uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
        cov_client_tick(now_ms);
        avic_bacnet_cov_transport_tick();
        maintenance_ms += delta_ms;
        while (maintenance_ms >= 1000u) {
            worker_datalink_maintenance_timer();
            maintenance_ms -= 1000u;
        }
        previous_ms = now_ms;
    }
    if (!monotonic_milliseconds(&now_ms) || now_ms < start_ms) {
        *kind = "discover_error";
        return error_payload("MONOTONIC_CLOCK_FAILED", "Monotonic clock became unavailable or moved backwards");
    }
    uint64_t total_elapsed = now_ms - start_ms;
    elapsed_ms = (unsigned)(total_elapsed > (uint64_t)UINT_MAX ? UINT_MAX : total_elapsed);

    json_t *devices = json_array();
    json_t *observations = json_array();
    unsigned unsupported_source_count = 0;
    if (!devices || !observations) {
        if (devices) json_decref(devices);
        if (observations) json_decref(observations);
        *kind = "discover_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate discovery result");
    }
    for (unsigned i = 0; i < discovery_count; ++i) {
        const discovery_entry_t *entry = &discovery_entries[i];
        char mac_hex[MAX_MAC_LEN * 2u + 1u] = {0};
        char adr_hex[MAX_MAC_LEN * 2u + 1u] = {0};
        for (unsigned j = 0; j < entry->source.mac_len && j < MAX_MAC_LEN; ++j)
            snprintf(mac_hex + j * 2u, sizeof(mac_hex) - j * 2u, "%02X", entry->source.mac[j]);
        for (unsigned j = 0; j < entry->source.len && j < MAX_MAC_LEN; ++j)
            snprintf(adr_hex + j * 2u, sizeof(adr_hex) - j * 2u, "%02X", entry->source.adr[j]);
        json_t *properties = avic_bacnet_source_address_is_unicast(&entry->source)
            ? discover_device_properties(entry, (unsigned)timeout) : NULL;
        json_t *device = json_pack("{s:i,s:i,s:i,s:i,s:i,s:s,s:i,s:s,s:b}",
            "device_instance", (int)entry->device_instance,
            "max_apdu", (int)entry->max_apdu,
            "segmentation", entry->segmentation,
            "vendor_id", (int)entry->vendor_id,
            "source_network", (int)entry->source.net,
            "source_mac_hex", mac_hex,
            "source_mac_length", (int)entry->source.mac_len,
            "source_address_hex", adr_hex,
            "address_conflict", entry->address_conflict != 0);
        if (device && properties &&
            json_object_set(device, "properties", properties) != 0) {
            json_decref(device);
            json_decref(properties);
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("OUT_OF_MEMORY",
                "Unable to attach Niagara-compatible Device properties");
        }
        if (properties) json_decref(properties);
        if (!device || json_array_append_new(devices, device) != 0) {
            if (device) json_decref(device);
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("OUT_OF_MEMORY", "Unable to build bounded discovery result");
        }

        /* Keep the native BACnet link identity. IP uses IPv4:UDP; MS/TP and
         * other datalinks use their routed BACnet network plus link MAC. */
        /* A routed BACnet source is identified by SNET/SADR. The
         * NPDU decoder may leave the link-layer MAC fields empty for that
         * remote address; do not discard it before checking the routed form. */
        const int has_routed_source =
            entry->source.net != 0u &&
            entry->source.net != BACNET_BROADCAST_NETWORK &&
            entry->source.len != 0u;
        if (entry->source.mac_len > MAX_MAC_LEN ||
            entry->source.len > MAX_MAC_LEN ||
            (entry->source.net == BACNET_BROADCAST_NETWORK) ||
            (entry->source.mac_len == 0u && !has_routed_source) ||
            (entry->source.net != 0u && entry->source.len == 0u)) {
            unsupported_source_count++;
            continue;
        }
        char protocol_address[96];
        int address_length;
        if (entry->source.net != 0u && entry->source.len != 0u) {
            char routed_mac_hex[MAX_MAC_LEN * 2u + 1u] = { 0 };
            for (unsigned j = 0u; j < entry->source.len; ++j) {
                (void)snprintf(routed_mac_hex + j * 2u,
                    sizeof(routed_mac_hex) - j * 2u,
                    "%02X", entry->source.adr[j]);
            }
            address_length = snprintf(protocol_address, sizeof(protocol_address),
                "network:%u/mac:%s/device-instance/%u",
                (unsigned)entry->source.net, routed_mac_hex,
                (unsigned)entry->device_instance);
        } else if (entry->source.mac_len == 6u) {
            unsigned source_port =
                ((unsigned)entry->source.mac[4] << 8) | entry->source.mac[5];
            address_length = snprintf(protocol_address, sizeof(protocol_address),
                "%u.%u.%u.%u:%u/device-instance/%u",
                (unsigned)entry->source.mac[0], (unsigned)entry->source.mac[1],
                (unsigned)entry->source.mac[2], (unsigned)entry->source.mac[3],
                source_port, (unsigned)entry->device_instance);
        } else {
            char mac_hex[MAX_MAC_LEN * 2u + 1u] = { 0 };
            for (unsigned j = 0u; j < entry->source.mac_len; ++j) {
                (void)snprintf(mac_hex + j * 2u, sizeof(mac_hex) - j * 2u,
                    "%02X", entry->source.mac[j]);
            }
            address_length = snprintf(protocol_address, sizeof(protocol_address),
                "network:%u/mac:%s/device-instance/%u",
                (unsigned)entry->source.net, mac_hex,
                (unsigned)entry->device_instance);
        }
        time_t observed_seconds = time(NULL);
        if (address_length < 0 || (size_t)address_length >= sizeof(protocol_address)
            || observed_seconds < 0
            || (uint64_t)observed_seconds > (uint64_t)INT64_MAX / 1000u) {
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("DISCOVERY_IDENTITY_FAILED",
                "BACnet/IP discovery source address or wall-clock timestamp is invalid");
        }
        json_t *observation = make_bacnet_discovery_observation(
            w, entry, protocol_address, (uint64_t)observed_seconds * 1000u,
            json_array_get(devices, json_array_size(devices) - 1) ?
                json_object_get(json_array_get(devices, json_array_size(devices) - 1), "properties") : NULL);
        if (!observation || json_array_append(observations, observation) != 0) {
            if (observation) json_decref(observation);
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("OUT_OF_MEMORY", "Unable to build BACnet discovery observation");
        }
        json_decref(observation);
    }
    *kind = "discover_result";
    return json_pack("{s:o,s:o,s:i,s:i,s:i,s:b,s:b}",
        "devices", devices, "observations", observations,
        "elapsed_ms", (int)elapsed_ms,
        "response_count", (int)discovery_count,
        "unsupported_source_count", (int)unsupported_source_count,
        "complete", !discovery_overflow, "overflow", discovery_overflow != 0);
}


/* Niagara BacnetDiscoverSchedulesJob: enumerate the Device Object_List,
 * retain Schedule (17) and Calendar (6), and read the revision-specific
 * discovery properties. This remains separate from Point Learn. */
static json_t *read_schedule_discovery_property(
    const discovery_entry_t *entry, uint32_t object_type,
    uint32_t object_instance, uint32_t property_id, unsigned timeout_ms)
{
    uint8_t raw[MAX_VALUE_BYTES];
    size_t raw_length = 0u;
    if (!read_object_property_raw(entry, object_type, object_instance,
            property_id, BACNET_ARRAY_ALL, timeout_ms,
            raw, sizeof(raw), &raw_length)) return NULL;
    json_t *decoded = NULL;
    if (object_type == OBJECT_SCHEDULE &&
        property_id == PROP_WEEKLY_SCHEDULE) {
        decoded = avic_bacnet_decode_weekly_schedule_property(raw, raw_length);
    } else {
        decoded = avic_bacnet_decode_application_value_or_sequence(raw, raw_length);
    }
    if (decoded && json_is_object(decoded)) json_object_del(decoded, "raw_hex");
    return decoded;
}

static int schedule_kind_from_typed_value(
    const json_t *typed_value,
    avic_bacnet_schedule_kind_t *schedule_kind)
{
    const json_t *type_value = typed_value
        ? json_object_get(typed_value, "value_type") : NULL;
    const char *type_name = json_is_string(type_value)
        ? json_string_value(type_value) : NULL;
    if (!type_name || !schedule_kind) return 0;
    if (strcmp(type_name, "boolean") == 0) {
        *schedule_kind = AVIC_BACNET_SCHEDULE_KIND_BOOLEAN;
    } else if (strcmp(type_name, "real") == 0) {
        *schedule_kind = AVIC_BACNET_SCHEDULE_KIND_NUMERIC;
    } else if (strcmp(type_name, "unsigned") == 0 ||
        strcmp(type_name, "signed") == 0 ||
        strcmp(type_name, "enumerated") == 0) {
        *schedule_kind = AVIC_BACNET_SCHEDULE_KIND_ENUM;
    } else if (strcmp(type_name, "character_string") == 0) {
        *schedule_kind = AVIC_BACNET_SCHEDULE_KIND_STRING;
    } else {
        return 0;
    }
    return 1;
}

static json_t *schedule_time_worker_value(
    const json_t *row, avic_bacnet_schedule_kind_t schedule_kind)
{
    const json_t *time = json_object_get(row, "time");
    const json_t *typed_value = json_object_get(row, "typed_value");
    if (!json_is_object(time) || !json_is_object(typed_value)) return NULL;
    json_t *time_value = json_pack("{s:i,s:i,s:i,s:i,s:b}",
        "hour", (int)json_integer_value(json_object_get(time, "hour")),
        "minute", (int)json_integer_value(json_object_get(time, "minute")),
        "second", (int)json_integer_value(json_object_get(time, "second")),
        "hundredths", (int)json_integer_value(json_object_get(time, "hundredths")),
        "unspecified", json_is_true(json_object_get(time, "unspecified")));
    if (!time_value) return NULL;
    json_t *value_copy = NULL;
    if (schedule_kind == AVIC_BACNET_SCHEDULE_KIND_BOOLEAN &&
        json_string_value(json_object_get(typed_value, "value_type")) &&
        strcmp(json_string_value(json_object_get(typed_value, "value_type")),
            "enumerated") == 0) {
        value_copy = json_pack("{s:s,s:o}",
            "value_type", "boolean",
            "value", json_deep_copy(json_object_get(row, "value")));
    } else {
        value_copy = json_deep_copy(typed_value);
    }
    json_t *result = json_object();
    if (!value_copy || !result ||
        json_object_set_new(result, "time", time_value) != 0 ||
        json_object_set_new(result, "value", value_copy) != 0) {
        if (value_copy) json_decref(value_copy);
        if (result) json_decref(result);
        else json_decref(time_value);
        return NULL;
    }
    return result;
}

static json_t *schedule_weekly_worker_value(
    const json_t *decoded, avic_bacnet_schedule_kind_t schedule_kind)
{
    const json_t *days = json_object_get(decoded, "days");
    if (!json_is_array(days) || json_array_size(days) != 7u) return NULL;
    json_t *week = json_array();
    if (!week) return NULL;
    for (size_t day_index = 0u; day_index < 7u; ++day_index) {
        const json_t *day = json_array_get(days, day_index);
        const json_t *rows = json_object_get(day, "time_values");
        if (!json_is_array(rows) || json_array_size(rows) > 512u) {
            json_decref(week);
            return NULL;
        }
        json_t *day_values = json_array();
        if (!day_values) {
            json_decref(week);
            return NULL;
        }
        for (size_t row_index = 0u; row_index < json_array_size(rows); ++row_index) {
            json_t *row = schedule_time_worker_value(json_array_get(rows, row_index), schedule_kind);
            if (!row || json_array_append_new(day_values, row) != 0) {
                if (row) json_decref(row);
                json_decref(day_values);
                json_decref(week);
                return NULL;
            }
        }
        if (json_array_append_new(week, day_values) != 0) {
            json_decref(day_values);
            json_decref(week);
            return NULL;
        }
    }
    json_t *result = json_object();
    if (!result ||
        json_object_set_new(result, "value_type", json_string("weekly_schedule")) != 0 ||
        json_object_set_new(result, "value", week) != 0) {
        if (result) json_decref(result);
        else json_decref(week);
        return NULL;
    }
    return result;
}

static json_t *schedule_event_worker_value(
    const json_t *event, avic_bacnet_schedule_kind_t schedule_kind)
{
    const json_t *period = json_object_get(event, "period");
    const json_t *rows = json_object_get(event, "time_values");
    const json_t *priority = json_object_get(event, "priority");
    const char *period_kind = json_string_value(json_object_get(event, "period_kind"));
    if (!json_is_object(period) || !json_is_array(rows) ||
        !json_is_integer(priority) || !period_kind) return NULL;

    json_t *period_value = NULL;
    const char *kind = period_kind;
    if (strcmp(period_kind, "calendar_reference") == 0) {
        period_value = json_deep_copy(period);
    } else if (strcmp(period_kind, "calendar_entry") == 0) {
        kind = json_string_value(json_object_get(period, "kind"));
        if (!kind) return NULL;
        if (strcmp(kind, "date") == 0) {
            period_value = json_deep_copy(json_object_get(period, "date"));
        } else if (strcmp(kind, "date_range") == 0) {
            period_value = json_pack("{s:o,s:o}",
                "start", json_deep_copy(json_object_get(period, "start")),
                "end", json_deep_copy(json_object_get(period, "end")));
        } else if (strcmp(kind, "week_n_day") == 0) {
            period_value = json_pack("{s:i,s:i,s:i}",
                "month", (int)json_integer_value(json_object_get(period, "month")),
                "week_of_month", (int)json_integer_value(json_object_get(period, "week_of_month")),
                "day_of_week", (int)json_integer_value(json_object_get(period, "day_of_week")));
        }
    }
    if (!period_value) return NULL;
    json_t *period_envelope = json_pack("{s:s,s:o}",
        "kind", kind, "value", period_value);
    json_decref(period_value);
    json_t *time_values = json_array();
    if (!period_envelope || !time_values) {
        if (period_envelope) json_decref(period_envelope);
        if (time_values) json_decref(time_values);
        return NULL;
    }
    for (size_t index = 0u; index < json_array_size(rows); ++index) {
        json_t *row = schedule_time_worker_value(json_array_get(rows, index), schedule_kind);
        if (!row || json_array_append_new(time_values, row) != 0) {
            if (row) json_decref(row);
            json_decref(period_envelope);
            json_decref(time_values);
            return NULL;
        }
    }
    json_t *body = json_pack("{s:o,s:o,s:i}",
        "period", period_envelope, "time_values", time_values,
        "priority", (int)json_integer_value(priority));
    json_decref(period_envelope);
    json_decref(time_values);
    if (!body) return NULL;
    json_t *result = json_pack("{s:s,s:o}",
        "value_type", "special_event", "value", body);
    json_decref(body);
    return result;
}

static json_t *calendar_entry_worker_value(const json_t *decoded)
{
    const json_t *entries = json_object_get(decoded, "entries");
    const json_t *entry = json_is_array(entries) && json_array_size(entries) == 1u
        ? json_array_get(entries, 0u) : NULL;
    const char *kind = json_string_value(json_object_get(entry, "kind"));
    if (!kind) return NULL;
    json_t *value = NULL;
    if (strcmp(kind, "date") == 0) {
        value = json_deep_copy(json_object_get(entry, "date"));
    } else if (strcmp(kind, "date_range") == 0) {
        value = json_pack("{s:o,s:o}",
            "start", json_deep_copy(json_object_get(entry, "start")),
            "end", json_deep_copy(json_object_get(entry, "end")));
    } else if (strcmp(kind, "week_n_day") == 0) {
        value = json_pack("{s:i,s:i,s:i}",
            "month", (int)json_integer_value(json_object_get(entry, "month")),
            "week_of_month", (int)json_integer_value(json_object_get(entry, "week_of_month")),
            "day_of_week", (int)json_integer_value(json_object_get(entry, "day_of_week")));
    }
    if (!value) return NULL;
    json_t *choice = json_pack("{s:s,s:o}", "kind", kind, "value", value);
    json_decref(value);
    if (!choice) return NULL;
    json_t *result = json_pack("{s:s,s:o}",
        "value_type", "calendar_entry", "value", choice);
    json_decref(choice);
    return result;
}

static int schedule_reference_list_is_present(const json_t *value)
{
    if (json_is_array(value)) return 1;
    if (!json_is_object(value)) return 0;
    const char *value_type = json_string_value(json_object_get(value, "value_type"));
    if (value_type && strcmp(value_type, "device_object_property_reference") == 0) {
        return 1;
    }
    return value_type && strcmp(value_type, "sequence") == 0 &&
        json_is_array(json_object_get(value, "value"));
}

static json_t *schedule_attach_wire_hex(json_t *value, const uint8_t *raw, size_t raw_length)
{
    static const char digits[] = "0123456789abcdef";
    if (!value || !json_is_object(value) || (!raw && raw_length != 0u) ||
        raw_length > 65536u || raw_length > (SIZE_MAX - 1u) / 2u) {
        if (value) json_decref(value);
        return NULL;
    }
    size_t hex_length = raw_length * 2u;
    char *hex = malloc(hex_length + 1u);
    if (!hex) {
        json_decref(value);
        return NULL;
    }
    for (size_t i = 0u; i < raw_length; ++i) {
        hex[i * 2u] = digits[raw[i] >> 4];
        hex[i * 2u + 1u] = digits[raw[i] & 0x0fu];
    }
    hex[hex_length] = '\0';
    json_t *wire = json_stringn(hex, hex_length);
    free(hex);
    if (!wire || json_object_set_new(value, "wire_hex", wire) != 0) {
        if (wire) json_decref(wire);
        json_decref(value);
        return NULL;
    }
    return value;
}

static json_t *read_schedule_wire_property(
    const discovery_entry_t *entry, uint32_t object_type,
    uint32_t object_instance, uint32_t property_id,
    BACNET_ARRAY_INDEX array_index, unsigned timeout_ms,
    avic_bacnet_schedule_kind_t schedule_kind)
{
    /* Weekly/Exception Schedule values are bounded at 64 KiB by the
     * schedule wire decoder. Do not truncate them at the generic 4 KiB
     * scalar-property buffer before the bounded decoder sees the payload. */
    uint8_t raw[65536u];
    size_t raw_length = 0u;
    if (!read_object_property_raw(entry, object_type, object_instance,
            property_id, array_index, timeout_ms,
            raw, sizeof(raw), &raw_length)) return NULL;
    if (object_type == OBJECT_SCHEDULE &&
        property_id == PROP_WEEKLY_SCHEDULE) {
        json_t *decoded = avic_bacnet_decode_weekly_schedule(
            raw, raw_length, schedule_kind);
        json_t *worker_value = decoded
            ? schedule_weekly_worker_value(decoded, schedule_kind) : NULL;
        if (decoded) json_decref(decoded);
        return schedule_attach_wire_hex(worker_value, raw, raw_length);
    }
    if (object_type == OBJECT_SCHEDULE &&
        property_id == PROP_EFFECTIVE_PERIOD) {
        return schedule_attach_wire_hex(
            avic_bacnet_decode_effective_period(raw, raw_length), raw, raw_length);
    }
    if (object_type == OBJECT_SCHEDULE &&
        property_id == PROP_EXCEPTION_SCHEDULE) {
        json_t *decoded = avic_bacnet_decode_exception_schedule(
            raw, raw_length, schedule_kind);
        const json_t *events = decoded ? json_object_get(decoded, "events") : NULL;
        json_t *worker_value = json_is_array(events) && json_array_size(events) == 1u
            ? schedule_event_worker_value(json_array_get(events, 0u), schedule_kind) : NULL;
        if (decoded) json_decref(decoded);
        return schedule_attach_wire_hex(worker_value, raw, raw_length);
    }
    if (object_type == OBJECT_CALENDAR && property_id == PROP_DATE_LIST) {
        json_t *decoded = avic_bacnet_decode_calendar_date_list(raw, raw_length);
        json_t *worker_value = decoded ? calendar_entry_worker_value(decoded) : NULL;
        if (decoded) json_decref(decoded);
        return schedule_attach_wire_hex(worker_value, raw, raw_length);
    }
    return avic_bacnet_decode_application_value_or_sequence(raw, raw_length);
}

static json_t *do_discover_schedules(
    worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, timeout_value, offset_value, limit_value;
    const discovery_entry_t *entry = NULL;
    if (!valid_schedule_discovery_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value > w->timeout_ms ||
        !intval(payload, "offset", &offset_value) ||
        offset_value < 0 || offset_value > 4096 ||
        !intval(payload, "limit", &limit_value) ||
        limit_value < 1 || limit_value > 32) {
        *kind = "schedule_discovery_error";
        return error_payload("INVALID_SCHEDULE_DISCOVERY",
            "Expected device_instance and configured timeout_ms");
    }
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "schedule_discovery_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "Schedule discovery requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "schedule_discovery_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Schedule discovery requires a previously discovered, unambiguous BACnet device");
    }

    json_t *revision_value = read_discovery_property(
        entry, PROP_PROTOCOL_REVISION, BACNET_ARRAY_ALL, (unsigned)timeout_value);
    json_t *revision_json = revision_value
        ? json_object_get(revision_value, "value") : NULL;
    if (!json_is_integer(revision_json)) {
        if (revision_value) json_decref(revision_value);
        *kind = "schedule_discovery_error";
        return error_payload("PROTOCOL_REVISION_READ_FAILED",
            "Niagara Schedule discovery requires the Device Protocol_Revision");
    }
    json_int_t revision = json_integer_value(revision_json);
    json_decref(revision_value);
    if (revision < 0 || revision > 255) {
        *kind = "schedule_discovery_error";
        return error_payload("PROTOCOL_REVISION_OUT_OF_RANGE",
            "Device Protocol_Revision is outside the supported BACnet range");
    }

    json_t *count_value = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_OBJECT_LIST, 0u, (unsigned)timeout_value);
    json_t *count_json = count_value ? json_object_get(count_value, "value") : NULL;
    if (!json_is_integer(count_json)) {
        if (count_value) json_decref(count_value);
        *kind = "schedule_discovery_error";
        return error_payload("OBJECT_LIST_COUNT_READ_FAILED",
            "Schedule discovery requires a valid Device Object_List array count");
    }
    json_int_t object_count = json_integer_value(count_json);
    json_decref(count_value);
    if (object_count < 0 || object_count > 4096) {
        *kind = "schedule_discovery_error";
        return error_payload("OBJECT_LIST_COUNT_OUT_OF_RANGE",
            "Device Object_List count exceeds the bounded 4096-object worker limit");
    }

    json_t *objects = json_array();
    if (!objects) {
        *kind = "schedule_discovery_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Schedule discovery results");
    }
    size_t schedules = 0u, calendars = 0u, property_errors = 0u;
    if (offset_value > object_count) {
        json_decref(objects);
        *kind = "schedule_discovery_error";
        return error_payload("SCHEDULE_OFFSET_OUT_OF_RANGE",
            "Schedule discovery offset exceeds Device Object_List count");
    }
    json_int_t end_index = offset_value + limit_value;
    if (end_index > object_count) end_index = object_count;
    for (json_int_t index = offset_value + 1; index <= end_index; ++index) {
        json_t *object_value = read_object_property(entry, OBJECT_DEVICE,
            entry->device_instance, PROP_OBJECT_LIST, (BACNET_ARRAY_INDEX)index,
            (unsigned)timeout_value);
        json_t *identifier = object_value
            ? json_object_get(object_value, "value") : NULL;
        json_t *type_json = identifier ? json_object_get(identifier, "object_type") : NULL;
        json_t *instance_json = identifier ? json_object_get(identifier, "instance") : NULL;
        if (!json_is_integer(type_json) || !json_is_integer(instance_json)) {
            if (object_value) json_decref(object_value);
            continue;
        }
        json_int_t object_type = json_integer_value(type_json);
        json_int_t object_instance = json_integer_value(instance_json);
        json_decref(object_value);
        if (object_type != OBJECT_SCHEDULE && object_type != OBJECT_CALENDAR) continue;

        const uint32_t schedule_ids[] = {
            PROP_SCHEDULE_DEFAULT, PROP_PRESENT_VALUE,
            PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES, PROP_DESCRIPTION
        };
        const uint32_t legacy_ids[] = {
            PROP_PRESENT_VALUE, PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES,
            PROP_DESCRIPTION
        };
        const uint32_t calendar_ids[] = { PROP_DESCRIPTION };
        const uint32_t *property_ids = calendar_ids;
        size_t property_count = sizeof(calendar_ids) / sizeof(calendar_ids[0]);
        if (object_type == OBJECT_SCHEDULE) {
            if (revision >= 4) {
                property_ids = schedule_ids;
                property_count = sizeof(schedule_ids) / sizeof(schedule_ids[0]);
            } else {
                property_ids = legacy_ids;
                property_count = sizeof(legacy_ids) / sizeof(legacy_ids[0]);
            }
        }

        json_t *properties = json_array();
        if (!properties) {
            json_decref(objects);
            *kind = "schedule_discovery_error";
            return error_payload("OUT_OF_MEMORY", "Unable to allocate Schedule properties");
        }
        for (size_t p = 0; p < property_count; ++p) {
            uint32_t property_id = property_ids[p];
            json_t *typed = read_schedule_discovery_property(entry,
                (uint32_t)object_type, (uint32_t)object_instance,
                property_id, (unsigned)timeout_value);
            json_t *record = json_pack("{s:i,s:s}",
                "property_id", (int)property_id,
                "status", typed ? "success" : "read_error");
            if (record && typed &&
                json_object_set_new(record, "typed_value", typed) != 0) {
                json_decref(record);
                record = NULL;
            } else if (!record && typed) {
                json_decref(typed);
            }
            if (!record || json_array_append_new(properties, record) != 0) {
                if (record) json_decref(record);
                json_decref(properties);
                json_decref(objects);
                *kind = "schedule_discovery_error";
                return error_payload("OUT_OF_MEMORY", "Unable to append Schedule property");
            }
            if (!json_is_string(json_object_get(record, "status")) ||
                strcmp(json_string_value(json_object_get(record, "status")), "success") != 0) {
                property_errors++;
            }
        }

        json_t *name = read_object_property(entry, (uint32_t)object_type,
            (uint32_t)object_instance, PROP_OBJECT_NAME, BACNET_ARRAY_ALL,
            (unsigned)timeout_value);
        json_t *item = json_pack("{s:i,s:I,s:o}",
            "object_type", (int)object_type,
            "object_instance", (json_int_t)object_instance,
            "properties", properties);
        if (!item) {
            if (name) json_decref(name);
            json_decref(objects);
            *kind = "schedule_discovery_error";
            return error_payload("OUT_OF_MEMORY", "Unable to build Schedule candidate");
        }
        if (name) {
            if (json_object_set_new(item, "name", name) != 0) {
                json_decref(item); json_decref(objects);
                *kind = "schedule_discovery_error";
                return error_payload("OUT_OF_MEMORY", "Unable to attach Schedule name");
            }
        }
        if (json_array_append_new(objects, item) != 0) {
            json_decref(item); json_decref(objects);
            *kind = "schedule_discovery_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append Schedule candidate");
        }
        if (object_type == OBJECT_SCHEDULE) schedules++; else calendars++;
    }

    json_t *result = json_pack("{s:i,s:i,s:i,s:I,s:I,s:I,s:I,s:I,s:I,s:b,s:o}",
        "device_instance", (int)device_value,
        "protocol_revision", (int)revision,
        "object_count", (int)object_count,
        "page_offset", (json_int_t)offset_value,
        "page_limit", (json_int_t)limit_value,
        "scanned_count", (json_int_t)(end_index - offset_value),
        "next_offset", (json_int_t)end_index,
        "schedule_count", (json_int_t)schedules,
        "calendar_count", (json_int_t)calendars,
        "complete", end_index >= object_count,
        "objects", objects);
    if (!result) {
        json_decref(objects);
        *kind = "schedule_discovery_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build Schedule discovery response");
    }
    json_object_set_new(result, "property_error_count",
        json_integer((json_int_t)property_errors));
    *kind = "schedule_discovery_result";
    return result;
}


static int valid_schedule_detail_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_instance", "timeout_ms",
        "exception_offset", "exception_limit"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

/* Niagara expands a selected Schedule after the manager list is populated.
 * Keep the potentially large weekly/exception values out of list responses. */
static json_t *do_read_schedule_details(
    worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, object_value, timeout_value;
    json_int_t exception_offset, exception_limit;
    const discovery_entry_t *entry = NULL;
    if (!valid_schedule_detail_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_instance", &object_value) ||
        object_value < 0 || object_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms ||
        !intval(payload, "exception_offset", &exception_offset) ||
        exception_offset < 0 || exception_offset > 512 ||
        !intval(payload, "exception_limit", &exception_limit) ||
        exception_limit < 1 || exception_limit > 16) {
        *kind = "schedule_details_error";
        return error_payload("INVALID_SCHEDULE_DETAILS",
            "Expected device_instance, Schedule object_instance and configured timeout_ms");
    }
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "schedule_details_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "Schedule detail read requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "schedule_details_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Schedule detail read requires a previously discovered, unambiguous device");
    }

    /* Niagara reads Schedule_Default on protocol revision 4 and newer.
     * Keep the legacy boundary explicit: older devices must not be sent an
     * unsupported property request. */
    json_t *revision_value = read_discovery_property(
        entry, PROP_PROTOCOL_REVISION, BACNET_ARRAY_ALL, (unsigned)timeout_value);
    json_t *revision_json = revision_value
        ? json_object_get(revision_value, "value") : NULL;
    if (!json_is_integer(revision_json) ||
        json_integer_value(revision_json) < 0 ||
        json_integer_value(revision_json) > 255) {
        if (revision_value) json_decref(revision_value);
        *kind = "schedule_details_error";
        return error_payload("PROTOCOL_REVISION_READ_FAILED",
            "Schedule detail expansion requires Device Protocol_Revision");
    }
    json_int_t protocol_revision = json_integer_value(revision_json);
    json_decref(revision_value);

    json_t *schedule_default = protocol_revision >= 4
        ? read_schedule_discovery_property(entry, OBJECT_SCHEDULE,
            (uint32_t)object_value, PROP_SCHEDULE_DEFAULT,
            (unsigned)timeout_value)
        : NULL;
    json_t *present_value = read_schedule_discovery_property(
        entry, OBJECT_SCHEDULE, (uint32_t)object_value,
        PROP_PRESENT_VALUE, (unsigned)timeout_value);
    json_t *references = read_schedule_discovery_property(
        entry, OBJECT_SCHEDULE, (uint32_t)object_value,
        PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES, (unsigned)timeout_value);
    avic_bacnet_schedule_kind_t schedule_kind;
    if (!schedule_kind_from_typed_value(schedule_default, &schedule_kind) &&
        !schedule_kind_from_typed_value(present_value, &schedule_kind)) {
        /* Niagara's type inference can be based on referenced PropertyInfo.
         * Preserve enumerated wire values here; the Rust importer resolves the
         * component type from the ordered reference list and normalizes binary
         * enumerations to Boolean only after that evidence is known. */
        if (schedule_reference_list_is_present(references)) {
            schedule_kind = AVIC_BACNET_SCHEDULE_KIND_ENUM;
        } else {
            if (schedule_default) json_decref(schedule_default);
            if (present_value) json_decref(present_value);
            if (references) json_decref(references);
            *kind = "schedule_details_error";
            return error_payload("SCHEDULE_VALUE_TYPE_UNRESOLVED",
                "Schedule type requires Schedule_Default, Present_Value or Niagara reference-list evidence");
        }
    }
    json_t *weekly = read_schedule_wire_property(
        entry, OBJECT_SCHEDULE, (uint32_t)object_value,
        PROP_WEEKLY_SCHEDULE, BACNET_ARRAY_ALL, (unsigned)timeout_value,
        schedule_kind);
    json_t *effective_period = read_schedule_wire_property(
        entry, OBJECT_SCHEDULE, (uint32_t)object_value,
        PROP_EFFECTIVE_PERIOD, BACNET_ARRAY_ALL, (unsigned)timeout_value,
        schedule_kind);
    json_t *exception_count_value = read_object_property(entry,
        OBJECT_SCHEDULE, (uint32_t)object_value, PROP_EXCEPTION_SCHEDULE,
        0u, (unsigned)timeout_value);
    json_t *exception_count_json = exception_count_value
        ? json_object_get(exception_count_value, "value") : NULL;
    if (!json_is_integer(exception_count_json)) {
        if (schedule_default) json_decref(schedule_default);
        if (present_value) json_decref(present_value);
        if (weekly) json_decref(weekly);
        if (effective_period) json_decref(effective_period);
        if (exception_count_value) json_decref(exception_count_value);
        if (references) json_decref(references);
        *kind = "schedule_details_error";
        return error_payload("EXCEPTION_SCHEDULE_COUNT_READ_FAILED",
            "Niagara Schedule expansion requires Exception_Schedule array index zero");
    }
    json_int_t exception_count = json_integer_value(exception_count_json);
    json_decref(exception_count_value);
    if (exception_count < 0 || exception_count > 512 ||
        exception_offset > exception_count) {
        if (schedule_default) json_decref(schedule_default);
        if (present_value) json_decref(present_value);
        if (weekly) json_decref(weekly);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        *kind = "schedule_details_error";
        return error_payload("EXCEPTION_SCHEDULE_COUNT_OUT_OF_RANGE",
            "Exception_Schedule count or requested offset exceeds the bounded range");
    }
    json_t *events = json_array();
    if (!events) {
        if (schedule_default) json_decref(schedule_default);
        if (present_value) json_decref(present_value);
        if (weekly) json_decref(weekly);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Exception_Schedule page");
    }
    json_int_t exception_end = exception_offset + exception_limit;
    if (exception_end > exception_count) exception_end = exception_count;
    for (json_int_t index = exception_offset + 1; index <= exception_end; ++index) {
        json_t *typed = read_schedule_wire_property(entry, OBJECT_SCHEDULE,
            (uint32_t)object_value, PROP_EXCEPTION_SCHEDULE,
            (BACNET_ARRAY_INDEX)index, (unsigned)timeout_value, schedule_kind);

        json_t *event = json_pack("{s:i,s:s}",
            "array_index", (int)index,
            "status", typed ? "success" : "read_error");
        if (event && typed && json_object_set_new(event, "typed_value", typed) != 0) {
            json_decref(event); event = NULL;
        } else if (!event && typed) {
            json_decref(typed);
        }
        if (!event || json_array_append_new(events, event) != 0) {
            if (event) json_decref(event);
            if (schedule_default) json_decref(schedule_default);
            if (present_value) json_decref(present_value);
            if (weekly) json_decref(weekly);
            if (effective_period) json_decref(effective_period);
            if (references) json_decref(references);
            json_decref(events);
            *kind = "schedule_details_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append Exception_Schedule event");
        }
    }
    json_t *default_record = json_pack("{s:i,s:s}",
        "property_id", (int)PROP_SCHEDULE_DEFAULT,
        "status", protocol_revision < 4 ? "not_supported"
            : (schedule_default ? "success" : "read_error"));
    if (!default_record) {
        if (schedule_default) json_decref(schedule_default);
        if (present_value) json_decref(present_value);
        if (weekly) json_decref(weekly);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        json_decref(events);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Schedule_Default record");
    }
    if (schedule_default &&
        json_object_set_new(default_record, "typed_value", schedule_default) != 0) {
        json_decref(default_record);
        if (weekly) json_decref(weekly);
        if (present_value) json_decref(present_value);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        json_decref(events);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to attach Schedule_Default value");
    }

    json_t *weekly_record = json_pack("{s:i,s:s}",
        "property_id", (int)PROP_WEEKLY_SCHEDULE,
        "status", weekly ? "success" : "read_error");
    if (!weekly_record) {
        json_decref(default_record);
        if (weekly) json_decref(weekly);
        if (present_value) json_decref(present_value);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        json_decref(events);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Weekly_Schedule record");
    }
    if (weekly && json_object_set_new(weekly_record, "typed_value", weekly) != 0) {
        json_decref(default_record); json_decref(weekly_record); json_decref(events);
        if (present_value) json_decref(present_value);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to attach Weekly_Schedule value");
    }

    json_t *present_record = json_pack("{s:i,s:s}",
        "property_id", (int)PROP_PRESENT_VALUE,
        "status", present_value ? "success" : "read_error");
    if (!present_record) {
        if (present_value) json_decref(present_value);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        json_decref(default_record); json_decref(weekly_record); json_decref(events);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Schedule Present_Value record");
    }
    if (present_value &&
        json_object_set_new(present_record, "typed_value", present_value) != 0) {
        json_decref(present_record); json_decref(default_record);
        json_decref(weekly_record); json_decref(events);
        if (effective_period) json_decref(effective_period);
        if (references) json_decref(references);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to attach Schedule Present_Value");
    }

    json_t *reference_record = json_pack("{s:i,s:s}",
        "property_id", (int)PROP_LIST_OF_OBJECT_PROPERTY_REFERENCES,
        "status", references ? "success" : "read_error");
    if (!reference_record) {
        if (references) json_decref(references);
        json_decref(default_record); json_decref(weekly_record);
        json_decref(present_record); json_decref(events);
        if (effective_period) json_decref(effective_period);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Schedule reference-list record");
    }
    if (references &&
        json_object_set_new(reference_record, "typed_value", references) != 0) {
        json_decref(reference_record); json_decref(default_record);
        json_decref(weekly_record); json_decref(present_record); json_decref(events);
        if (effective_period) json_decref(effective_period);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to attach Schedule reference list");
    }
    json_t *result = json_pack("{s:i,s:i,s:i,s:o,s:o,s:o,s:o,s:i,s:i,s:i,s:b,s:o}",
        "device_instance", (int)device_value,
        "object_instance", (int)object_value,
        "protocol_revision", (int)protocol_revision,
        "schedule_default", default_record,
        "present_value", present_record,
        "weekly_schedule", weekly_record,
        "reference_list", reference_record,
        "exception_count", (int)exception_count,
        "exception_offset", (int)exception_offset,
        "exception_next_offset", (int)exception_end,
        "exception_complete", exception_end >= exception_count,
        "exception_events", events);
    if (!result) {
        json_decref(default_record);
        json_decref(present_record);
        json_decref(weekly_record);
        json_decref(reference_record);
        json_decref(events);
        if (effective_period) json_decref(effective_period);
        *kind = "schedule_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build Schedule detail response");
    }
    if (effective_period) {
        if (json_object_set_new(result, "effective_period", effective_period) != 0) {
            json_decref(result);
            *kind = "schedule_details_error";
            return error_payload("OUT_OF_MEMORY", "Unable to attach Schedule Effective_Period");
        }
    } else {
        json_object_set_new(result, "effective_period", json_null());
    }
    json_object_set_new(result, "schedule_kind",
        json_string(schedule_kind == AVIC_BACNET_SCHEDULE_KIND_BOOLEAN ? "boolean" :
            schedule_kind == AVIC_BACNET_SCHEDULE_KIND_NUMERIC ? "numeric" :
            schedule_kind == AVIC_BACNET_SCHEDULE_KIND_ENUM ? "enum" : "string"));
    *kind = "schedule_details_result";
    return result;
}


static int valid_calendar_detail_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_instance", "timeout_ms", "offset", "limit"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static json_t *do_read_calendar_details(
    worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, object_value, timeout_value, offset_value, limit_value;
    const discovery_entry_t *entry = NULL;
    if (!valid_calendar_detail_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_instance", &object_value) ||
        object_value < 0 || object_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms ||
        !intval(payload, "offset", &offset_value) ||
        offset_value < 0 || offset_value > 512 ||
        !intval(payload, "limit", &limit_value) ||
        limit_value < 1 || limit_value > 16) {
        *kind = "calendar_details_error";
        return error_payload("INVALID_CALENDAR_DETAILS",
            "Expected bounded Calendar Date_List page request");
    }
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "calendar_details_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "Calendar detail read requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "calendar_details_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Calendar detail read requires a previously discovered, unambiguous device");
    }
    json_t *count_value = read_object_property(entry, OBJECT_CALENDAR,
        (uint32_t)object_value, PROP_DATE_LIST, 0u, (unsigned)timeout_value);
    json_t *count_json = count_value ? json_object_get(count_value, "value") : NULL;
    if (!json_is_integer(count_json)) {
        if (count_value) json_decref(count_value);
        *kind = "calendar_details_error";
        return error_payload("DATE_LIST_COUNT_READ_FAILED",
            "Calendar expansion requires Date_List array index zero");
    }
    json_int_t entry_count = json_integer_value(count_json);
    json_decref(count_value);
    if (entry_count < 0 || entry_count > 512 || offset_value > entry_count) {
        *kind = "calendar_details_error";
        return error_payload("DATE_LIST_COUNT_OUT_OF_RANGE",
            "Calendar Date_List count or requested offset exceeds the bounded range");
    }
    json_t *entries = json_array();
    if (!entries) {
        *kind = "calendar_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Calendar Date_List page");
    }
    json_int_t end_index = offset_value + limit_value;
    if (end_index > entry_count) end_index = entry_count;
    for (json_int_t index = offset_value + 1; index <= end_index; ++index) {
        json_t *typed = read_schedule_wire_property(entry, OBJECT_CALENDAR,
            (uint32_t)object_value, PROP_DATE_LIST,
            (BACNET_ARRAY_INDEX)index, (unsigned)timeout_value,
            AVIC_BACNET_SCHEDULE_KIND_BOOLEAN);
        json_t *record = json_pack("{s:i,s:s}",
            "array_index", (int)index,
            "status", typed ? "success" : "read_error");
        if (record && typed && json_object_set_new(record, "typed_value", typed) != 0) {
            json_decref(record); record = NULL;
        } else if (!record && typed) {
            json_decref(typed);
        }
        if (!record || json_array_append_new(entries, record) != 0) {
            if (record) json_decref(record);
            json_decref(entries);
            *kind = "calendar_details_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append Calendar Date_List entry");
        }
    }
    json_t *result = json_pack("{s:i,s:i,s:i,s:i,s:i,s:b,s:o}",
        "device_instance", (int)device_value,
        "object_instance", (int)object_value,
        "entry_count", (int)entry_count,
        "entry_offset", (int)offset_value,
        "entry_next_offset", (int)end_index,
        "entry_complete", end_index >= entry_count,
        "entries", entries);
    if (!result) {
        json_decref(entries);
        *kind = "calendar_details_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build Calendar Date_List response");
    }
    *kind = "calendar_details_result";
    return result;
}

static json_t *do_read(worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, type_value, instance_value, property_value, timeout_value;
    json_int_t array_index_value = (json_int_t)BACNET_ARRAY_ALL;
    BACNET_ARRAY_INDEX array_index = BACNET_ARRAY_ALL;
    uint64_t readback_sequence = 0u;
    json_int_t readback_observed_at_ns = 0;
    const discovery_entry_t *entry = NULL;
    json_t *array_index_json = json_object_get(payload, "array_index");
    if (array_index_json) {
        if (!json_is_integer(array_index_json)) {
            *kind = "read_error";
            return error_payload("INVALID_READ",
                "array_index must be an integer in the BACnet unsigned 32-bit range");
        }
        array_index_value = json_integer_value(array_index_json);
        if (array_index_value < 0 || (uint64_t)array_index_value > UINT32_MAX) {
            *kind = "read_error";
            return error_payload("INVALID_READ",
                "array_index is outside the BACnet unsigned 32-bit range");
        }
        array_index = (BACNET_ARRAY_INDEX)(uint32_t)array_index_value;
    }
    if (!valid_bacnet_read_keys(payload)
        || !intval(payload, "device_instance", &device_value)
        || device_value < 0 || device_value > BACNET_MAX_INSTANCE
        || !intval(payload, "object_type", &type_value)
        || type_value < 0 || type_value >= MAX_BACNET_OBJECT_TYPE
        || !intval(payload, "object_instance", &instance_value)
        || instance_value < 0 || instance_value > BACNET_MAX_INSTANCE
        || !intval(payload, "property_id", &property_value)
        || property_value < 0 || property_value >= MAX_BACNET_PROPERTY_ID
        || !intval(payload, "timeout_ms", &timeout_value)
        || timeout_value < 100 || timeout_value > 30000
        || (unsigned)timeout_value != w->timeout_ms) {
        *kind = "read_error";
        return error_payload("INVALID_READ",
            "BACnet ReadProperty parameters are invalid or outside worker scope");
    }

    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "read_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "ReadProperty requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "read_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "ReadProperty requires a previously discovered, unambiguous BACnet device");
    }

    uint8_t raw[MAX_VALUE_BYTES];
    size_t raw_length = 0u;
    if (!read_object_property_raw(
            entry, (uint32_t)type_value, (uint32_t)instance_value,
            (uint32_t)property_value, array_index, (unsigned)timeout_value,
            raw, sizeof(raw), &raw_length)) {
        *kind = "read_error";
        return error_payload("READ_PROPERTY_FAILED",
            "BACnet ReadProperty failed, timed out, or returned no application data");
    }
    json_t *decoded = avic_bacnet_decode_application_value_or_sequence(raw, raw_length);
    if (!decoded) {
        *kind = "read_error";
        return error_payload("UNSUPPORTED_OR_MALFORMED_APPLICATION_DATA",
            "ReadProperty ACK did not contain supported BACnet application data");
    }
    if (!next_worker_readback_evidence(&readback_sequence, &readback_observed_at_ns)) {
        json_decref(decoded);
        *kind = "read_error";
        return error_payload("READBACK_EVIDENCE_UNAVAILABLE",
            "ReadProperty succeeded but trusted readback evidence could not be stamped");
    }

    uint32_t status_flags = 0u;
    if (!read_object_status_flags(entry, (uint32_t)type_value,
            (uint32_t)instance_value, (unsigned)timeout_value, &status_flags)) {
        json_decref(decoded);
        *kind = "read_error";
        return error_payload("STATUS_FLAGS_READ_FAILED",
            "ReadProperty succeeded but the device Status_Flags property could not be established");
    }
    int delivery = avic_bacnet_telemetry_publish_read(
        w->telemetry, (uint32_t)device_value, (uint32_t)type_value,
        (uint32_t)instance_value, (uint32_t)property_value,
        (uint32_t)array_index, decoded, status_flags);
    if (delivery < 0) {
        json_decref(decoded);
        *kind = "read_error";
        return error_payload("TELEMETRY_INGRESS_REJECTED",
            "BACnet value decoded but trusted Station Runtime rejected the telemetry batch");
    }

    json_t *result = json_pack("{s:i,s:i,s:i,s:i,s:I,s:I,s:I,s:i,s:o,s:s}",
        "device_instance", (int)device_value,
        "object_type", (int)type_value,
        "object_instance", (int)instance_value,
        "property_id", (int)property_value,
        "array_index", (json_int_t)array_index,
        "readback_sequence", (json_int_t)readback_sequence,
        "readback_observed_at_ns", readback_observed_at_ns,
        "application_data_length", (int)raw_length,
        "typed_value", decoded,
        "telemetry_delivery",
        delivery == 1 ? "ingress_admitted" : (delivery == 2 ? "disabled" : "unmapped"));
    if (!result) {
        json_decref(decoded);
        *kind = "read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build ReadProperty result");
    }
    *kind = "read_result";
    return result;
}

static int probe_priority_array(
    const discovery_entry_t *entry,
    uint32_t object_type,
    uint32_t object_instance,
    unsigned timeout_ms);

static json_t *do_write_point(worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, type_value, instance_value, property_value;
    json_int_t array_index_value, priority_value, timeout_value, reservation_sequence;
    uint64_t readback_sequence = 0u;
    json_int_t readback_observed_at_ns = 0;
    const discovery_entry_t *entry = NULL;
    json_t *value = json_object_get(payload, "value");
    uint8_t encoded[MAX_VALUE_BYTES];
    uint8_t readback_raw[MAX_VALUE_BYTES];
    uint8_t priority_slot_raw[MAX_VALUE_BYTES];
    size_t readback_length = 0u;
    size_t priority_slot_length = 0u;
    int encoded_length;
    json_t *readback = NULL;
    json_t *priority_slot = NULL;

    if (!valid_bacnet_write_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_type", &type_value) ||
        type_value < 0 || type_value >= MAX_BACNET_OBJECT_TYPE ||
        !intval(payload, "object_instance", &instance_value) ||
        instance_value < 0 || instance_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "property_id", &property_value) ||
        property_value != PROP_PRESENT_VALUE ||
        !intval(payload, "array_index", &array_index_value) ||
        (uint64_t)array_index_value != (uint64_t)BACNET_ARRAY_ALL ||
        !intval(payload, "priority", &priority_value) ||
        priority_value < 1 || priority_value > 16 ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms ||
        !strval(payload, "command_id") ||
        strlen(strval(payload, "command_id")) > 128u ||
        !intval(payload, "reservation_sequence", &reservation_sequence) ||
        reservation_sequence <= 0 ||
        !valid_bacnet_point_write_value((uint32_t)type_value, value)) {
        *kind = "write_error";
        return error_payload("INVALID_WRITE",
            "WriteProperty accepts typed Present_Value writes or NULL priority-slot relinquish for commandable AV/AO, BV/BO or MSV/MSO");
    }

    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "write_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "WriteProperty requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict ||
        !avic_bacnet_source_address_is_unicast(&entry->source)) {
        *kind = "write_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "WriteProperty requires a previously discovered, unambiguous BACnet device");
    }

    if (!probe_priority_array(entry, (uint32_t)type_value,
            (uint32_t)instance_value, (unsigned)timeout_value)) {
        *kind = "write_error";
        return error_payload("PRIORITY_ARRAY_UNAVAILABLE",
            "Remote object does not expose a readable Priority_Array; command was not sent");
    }

    if (!multistate_present_value_in_range(
            entry, (uint32_t)type_value, (uint32_t)instance_value,
            value, (unsigned)timeout_value)) {
        *kind = "write_error";
        return error_payload("MULTISTATE_PRESENT_VALUE_OUT_OF_RANGE",
            "Multi-State Present_Value must be within 1..Number_Of_States; unreadable limits fail closed");
    }

    encoded_length = avic_bacnet_server_encode_point_write_value(
        (uint32_t)type_value, PROP_PRESENT_VALUE,
        value, encoded, sizeof(encoded));
    if (encoded_length <= 0 || (size_t)encoded_length > sizeof(encoded)) {
        *kind = "write_error";
        return error_payload("INVALID_WRITE_VALUE",
            "Typed command value could not be encoded as BACnet application data");
    }

    BACNET_ADDRESS destination = entry->source;
    write_target = entry->source;
    write_state = 0;
    write_invoke_id = 0;
    write_error_class = write_error_code = write_abort_reason = write_reject_reason = 0;
    address_add(entry->device_instance,
        entry->max_apdu ? entry->max_apdu : MAX_APDU, &entry->source);
    address_set_device_TTL(entry->device_instance, 0u, true);
    write_invoke_id = Send_Write_Property_Request_Data_Address(
        &destination,
        (uint16_t)(entry->max_apdu ? entry->max_apdu : MAX_APDU),
        (BACNET_OBJECT_TYPE)type_value,
        (uint32_t)instance_value,
        PROP_PRESENT_VALUE,
        encoded,
        encoded_length,
        (uint8_t)priority_value,
        BACNET_ARRAY_ALL);
    if (!write_invoke_id) {
        *kind = "write_error";
        return error_payload("WRITE_REQUEST_NOT_SENT",
            "BACnet Stack could not allocate or transmit a WriteProperty request");
    }

    uint64_t start_ms = 0, previous_ms = 0, now_ms = 0, maintenance_ms = 0;
    if (!monotonic_milliseconds(&start_ms)) {
        write_state = -6;
    } else {
        previous_ms = start_ms;
        while (write_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                write_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= (uint64_t)timeout_value) break;
            uint64_t remaining = (uint64_t)timeout_value - elapsed;
            uint16_t receive_timeout =
                (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = {0};
            uint8_t rx[MAX_MPDU] = {0};
            uint16_t received =
                worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0) dispatch_bacnet_network_npdu(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                write_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds(
                (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                worker_datalink_maintenance_timer();
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(write_invoke_id) && write_state == 0)
                write_state = -5;
        }
    }

    int acknowledged = write_state == 1;
    if (write_invoke_id && !tsm_invoke_id_free(write_invoke_id))
        tsm_free_invoke_id(write_invoke_id);
    write_invoke_id = 0;
    if (!acknowledged) {
        *kind = "write_error";
        if (write_state == -2)
            return json_pack("{s:s,s:s,s:i,s:i}",
                "code", "BACNET_ERROR", "message", "Remote BACnet device rejected WriteProperty",
                "error_class", (int)write_error_class, "error_code", (int)write_error_code);
        if (write_state == -3)
            return json_pack("{s:s,s:s,s:i}",
                "code", "BACNET_ABORT", "message", "Remote BACnet device aborted WriteProperty",
                "abort_reason", (int)write_abort_reason);
        if (write_state == -4)
            return json_pack("{s:s,s:s,s:i}",
                "code", "BACNET_REJECT", "message", "Remote BACnet device rejected WriteProperty APDU",
                "reject_reason", (int)write_reject_reason);
        return error_payload(write_state == -5 ? "WRITE_TIMEOUT" : "WRITE_ACK_MISSING",
            "WriteProperty did not receive a valid SimpleACK before its deadline");
    }

    /* Verify the exact commanded Priority_Array slot for every write.
     * Present_Value may legitimately differ when a higher-priority slot owns
     * the effective value; for relinquish, the selected slot must be BACnet NULL. */
    if (!read_object_property_raw(
            entry, (uint32_t)type_value, (uint32_t)instance_value,
            87u, (uint32_t)priority_value, (unsigned)timeout_value,
            priority_slot_raw, sizeof(priority_slot_raw), &priority_slot_length)) {
        *kind = "write_error";
        return error_payload("PRIORITY_SLOT_READBACK_FAILED",
            "WriteProperty was acknowledged but the selected Priority_Array slot could not be read");
    }
    priority_slot = avic_bacnet_decode_application_value_or_sequence(
        priority_slot_raw, priority_slot_length);
    if (!priority_slot) {
        *kind = "write_error";
        return error_payload("PRIORITY_SLOT_READBACK_DECODE_FAILED",
            "WriteProperty was acknowledged but the selected Priority_Array slot could not be decoded");
    }
    if (!avic_bacnet_priority_slot_matches_write_value(
            (uint32_t)type_value, priority_slot, value)) {
        json_decref(priority_slot);
        *kind = "write_error";
        return error_payload("PRIORITY_SLOT_VALUE_MISMATCH",
            "WriteProperty was acknowledged but the selected Priority_Array slot does not contain the requested value");
    }

    if (!read_object_property_raw(
            entry, (uint32_t)type_value, (uint32_t)instance_value,
            PROP_PRESENT_VALUE, BACNET_ARRAY_ALL, (unsigned)timeout_value,
            readback_raw, sizeof(readback_raw), &readback_length)) {
        *kind = "write_error";
        return error_payload("WRITE_ACK_READBACK_FAILED",
            "Remote controller acknowledged WriteProperty but Present_Value readback failed");
    }
    readback = avic_bacnet_decode_application_value_or_sequence(
        readback_raw, readback_length);
    if (!readback) {
        *kind = "write_error";
        return error_payload("WRITE_ACK_READBACK_DECODE_FAILED",
            "Remote controller acknowledged WriteProperty but readback could not be decoded");
    }

    uint32_t status_flags = 0u;
    if (!read_object_status_flags(entry, (uint32_t)type_value,
            (uint32_t)instance_value, (unsigned)timeout_value, &status_flags)) {
        json_decref(priority_slot);
        json_decref(readback);
        *kind = "write_error";
        return error_payload("WRITE_READBACK_STATUS_FLAGS_FAILED",
            "WriteProperty was acknowledged but Status_Flags could not be read for the verified value");
    }
    int delivery = avic_bacnet_telemetry_publish_read(
        w->telemetry, (uint32_t)device_value, (uint32_t)type_value,
        (uint32_t)instance_value, PROP_PRESENT_VALUE, (uint32_t)BACNET_ARRAY_ALL,
        readback, status_flags);
    if (delivery < 0) {
        json_decref(readback);
        *kind = "write_error";
        return error_payload("WRITE_READBACK_INGRESS_REJECTED",
            "WriteProperty succeeded but Station Runtime rejected the readback value");
    }

    if (!next_worker_readback_evidence(&readback_sequence, &readback_observed_at_ns)) {
        json_decref(priority_slot);
        json_decref(readback);
        *kind = "write_error";
        return error_payload("READBACK_EVIDENCE_UNAVAILABLE",
            "WriteProperty readback succeeded but trusted readback evidence could not be stamped");
    }

    json_t *result = json_pack("{s:s,s:I,s:I,s:I,s:i,s:i,s:i,s:i,s:i,s:b,s:o,s:o,s:s}",
        "command_id", strval(payload, "command_id"),
        "reservation_sequence", (json_int_t)reservation_sequence,
        "readback_sequence", (json_int_t)readback_sequence,
        "readback_observed_at_ns", readback_observed_at_ns,
        "device_instance", (int)device_value,
        "object_type", (int)type_value,
        "object_instance", (int)instance_value,
        "property_id", PROP_PRESENT_VALUE,
        "priority", (int)priority_value,
        "acknowledged", 1,
        "priority_slot", priority_slot,
        "readback", readback,
        "telemetry_delivery",
        delivery == 1 ? "ingress_admitted" : (delivery == 2 ? "disabled" : "unmapped"));
    if (!result) {
        json_decref(priority_slot);
        json_decref(readback);
        *kind = "write_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build WriteProperty result");
    }
    *kind = "write_result";
    return result;
}

/* Stage 1 of Niagara Point Manager discovery: enumerate Device.Object_List.
 * Niagara treats an unreadable Object_List as a failed discovery job; never
 * publish a partial object inventory as a successful result. */

static int valid_poll_batch_keys(json_t *payload) {
    static const char *const allowed[] = {
        "network_number", "device_instance", "items", "use_rpm", "timeout_ms", "max_apdu"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_poll_batch_item(json_t *item) {
    static const char *const allowed[] = {
        "point_id", "object_type", "object_instance", "property_id", "array_index"
    };
    return json_is_object(item) &&
        object_has_only_keys(item, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

/* One PollList is scoped to one remote Device Instance. Rust owns scheduling,
 * APDU adaptation and RPM capability; this command only executes the selected
 * transport strategy and returns one correlated result per requested point. */
static json_t *do_poll_batch(worker_t *w, json_t *payload, const char **kind)
{
    json_int_t network_value, device_value, timeout_value, max_apdu_value = 0;
    json_t *items = json_object_get(payload, "items");
    json_t *use_rpm_json = json_object_get(payload, "use_rpm");
    json_t *max_apdu_json = json_object_get(payload, "max_apdu");
    if (!valid_poll_batch_keys(payload) ||
        !intval(payload, "network_number", &network_value) ||
        network_value <= 0 || network_value >= UINT16_MAX ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms ||
        !json_is_boolean(use_rpm_json) ||
        (max_apdu_json && (!json_is_integer(max_apdu_json) ||
            (max_apdu_value = json_integer_value(max_apdu_json)) < 50 ||
            (uint64_t)max_apdu_value > UINT16_MAX)) ||
        !json_is_array(items) || json_array_size(items) == 0u ||
        json_array_size(items) > BACNET_RPM_MAX_SPECS) {
        *kind = "poll_batch_error";
        return error_payload("INVALID_POLL_BATCH",
            "Expected one network_number and device_instance, bounded items, use_rpm and configured timeout_ms");
    }

    const discovery_entry_t *entry = NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value &&
            discovery_entries[i].network_number == (uint16_t)network_value) {
            if (entry) {
                *kind = "poll_batch_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "PollList requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict || entry->max_apdu == 0u) {
        *kind = "poll_batch_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "PollList requires a discovered device with a unique source address and APDU");
    }

    // Station supplies the per-device adaptive ceiling. Clamp it to the
    // remote I-Am maximum already held by this Worker; never enlarge the peer's APDU.
    discovery_entry_t effective_entry = *entry;
    if (max_apdu_json && (unsigned)max_apdu_value < effective_entry.max_apdu)
        effective_entry.max_apdu = (unsigned)max_apdu_value;
    const discovery_entry_t *poll_entry = &effective_entry;

    size_t count = json_array_size(items);
    for (size_t i = 0; i < count; ++i) {
        json_t *item = json_array_get(items, i);
        json_t *point_id = item ? json_object_get(item, "point_id") : NULL;
        json_int_t type, instance, property, array_index;
        if (!valid_poll_batch_item(item) ||
            !json_is_string(point_id) || json_string_length(point_id) == 0u ||
            json_string_length(point_id) > 128u ||
            !intval(item, "object_type", &type) ||
            type < 0 || type >= MAX_BACNET_OBJECT_TYPE ||
            !intval(item, "object_instance", &instance) ||
            instance < 0 || instance > BACNET_MAX_INSTANCE ||
            !intval(item, "property_id", &property) ||
            property < 0 || property >= MAX_BACNET_PROPERTY_ID ||
            !intval(item, "array_index", &array_index) ||
            array_index < 0 || (uint64_t)array_index > UINT32_MAX) {
            *kind = "poll_batch_error";
            return error_payload("INVALID_POLL_BATCH_ITEM",
                "Every PollList item requires point_id, valid object/property identifiers and array_index");
        }
        for (size_t j = 0; j < i; ++j) {
            json_t *prior = json_array_get(items, j);
            if (strcmp(json_string_value(point_id),
                    json_string_value(json_object_get(prior, "point_id"))) == 0) {
                *kind = "poll_batch_error";
                return error_payload("DUPLICATE_POLL_POINT",
                    "A PollList cannot contain the same point_id more than once");
            }
        }
    }

    json_t *rows = NULL;
    int use_rpm = json_is_true(use_rpm_json);
    if (use_rpm) {
        rpm_last_state = 0;
        rpm_last_error_class = rpm_last_error_code = rpm_last_abort_reason = rpm_last_reject_reason = 0u;
        rows = read_object_values_rpm_group(poll_entry, items, 0u,
            (unsigned)count, (unsigned)timeout_value, 3);
        if (!rows) {
            json_t *failure = json_pack("{s:s,s:i,s:i,s:i,s:i,s:i,s:i}",
                "code", rpm_last_state == -4 ? "BACNET_REJECT" :
                    (rpm_last_state == -2 ? "BACNET_ERROR" :
                    (rpm_last_state == -3 ? "BACNET_ABORT" : "RPM_BATCH_FAILED")),
                "reject_reason", (int)rpm_last_reject_reason,
                "error_class", (int)rpm_last_error_class,
                "error_code", (int)rpm_last_error_code,
                "abort_reason", (int)rpm_last_abort_reason,
                "protocol_state", rpm_last_state,
                "remote_max_apdu", (int)entry->max_apdu);
            *kind = "poll_batch_error";
            return failure ? failure : error_payload("RPM_BATCH_FAILED",
                "ReadPropertyMultiple did not return a valid PollList response");
        }
    }

    json_t *results = json_array();
    if (!results) {
        if (rows) json_decref(rows);
        *kind = "poll_batch_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate PollList result");
    }

    for (size_t i = 0; i < count; ++i) {
        json_t *item = json_array_get(items, i);
        json_int_t type = json_integer_value(json_object_get(item, "object_type"));
        json_int_t instance = json_integer_value(json_object_get(item, "object_instance"));
        json_int_t property = json_integer_value(json_object_get(item, "property_id"));
        json_int_t array_index = json_integer_value(json_object_get(item, "array_index"));
        const char *point_id = json_string_value(json_object_get(item, "point_id"));
        json_t *typed = NULL;
        json_t *row = NULL;
        const char *status = "success";
        const char *status_flags_status = "not_attempted";
        uint32_t status_flags = 0u;
        int status_flags_valid = 0;
        int delivery = 0;
        unsigned raw_length = 0u;

        if (rows) {
            json_t *rpm_row = json_array_get(rows, i);
            json_t *rpm_status = rpm_row ? json_object_get(rpm_row, "status") : NULL;
            json_t *rpm_value = rpm_row ? json_object_get(rpm_row, "typed_value") : NULL;
            if (json_is_string(rpm_status) &&
                strcmp(json_string_value(rpm_status), "success") == 0 && rpm_value) {
                typed = json_deep_copy(rpm_value);
                json_t *length_json = json_object_get(rpm_row, "application_data_length");
                raw_length = json_is_integer(length_json) &&
                    json_integer_value(length_json) > 0
                    ? (unsigned)json_integer_value(length_json) : 0u;
                if (!typed) status = "decode_error";
            } else {
                status = "property_error";
            }
        } else {
            uint8_t raw[MAX_VALUE_BYTES];
            size_t length = 0u;
            if (read_object_property_raw(poll_entry, (uint32_t)type, (uint32_t)instance,
                    (uint32_t)property, (BACNET_ARRAY_INDEX)(uint32_t)array_index,
                    (unsigned)timeout_value, raw, sizeof(raw), &length)) {
                typed = avic_bacnet_decode_application_value_or_sequence(raw, length);
                raw_length = (unsigned)length;
                if (!typed) status = "decode_error";
            } else {
                status = "read_error";
            }
        }

        if (typed) {
            json_t *status_value = read_object_property(poll_entry,
                (uint32_t)type, (uint32_t)instance, PROP_STATUS_FLAGS,
                BACNET_ARRAY_ALL, (unsigned)timeout_value);
            if (status_value) {
                status_flags_valid =
                    avic_bacnet_status_flags_decode(status_value, &status_flags);
                json_decref(status_value);
            }
            status_flags_status = status_flags_valid ? "success" : "read_error";
            if (!status_flags_valid) {
                /* Do not publish a fresh GOOD sample when the standard
                 * Status_Flags property could not be established. */
                status = "status_flags_error";
            } else {
                delivery = avic_bacnet_telemetry_publish_read(w->telemetry,
                    (uint32_t)device_value, (uint32_t)type, (uint32_t)instance,
                    (uint32_t)property, (uint32_t)array_index, typed, status_flags);
                if (delivery < 0) status = "telemetry_error";
            }
        }

        row = json_pack("{s:s,s:s,s:i,s:I,s:i,s:I,s:s,s:i}",
            "point_id", point_id,
            "status", status,
            "object_type", (int)type,
            "object_instance", (json_int_t)instance,
            "property_id", (int)property,
            "array_index", (json_int_t)array_index,
            "telemetry_delivery", !status_flags_valid && typed ? "not_attempted" :
                (delivery == 1 ? "ingress_admitted" :
                (delivery == 2 ? "disabled" : "unmapped")),
            "application_data_length", (int)raw_length);
        if (row && json_object_set_new(row, "status_flags_status",
                json_string(status_flags_status)) != 0) {
            json_decref(row);
            row = NULL;
        }
        if (row && status_flags_valid &&
            json_object_set_new(row, "status_flags",
                json_integer((json_int_t)status_flags)) != 0) {
            json_decref(row);
            row = NULL;
        }
        if (row && typed && json_object_set(row, "typed_value", typed) != 0) {
            json_decref(row);
            row = NULL;
        }
        if (row && rows) {
            json_t *rpm_row = json_array_get(rows, i);
            json_t *error_class = rpm_row ? json_object_get(rpm_row, "error_class") : NULL;
            json_t *error_code = rpm_row ? json_object_get(rpm_row, "error_code") : NULL;
            if (error_class) json_object_set(row, "error_class", error_class);
            if (error_code) json_object_set(row, "error_code", error_code);
        }
        if (!row || json_array_append_new(results, row) != 0) {
            if (row) json_decref(row);
            if (typed) json_decref(typed);
            if (rows) json_decref(rows);
            json_decref(results);
            *kind = "poll_batch_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append PollList point result");
        }
        if (typed) json_decref(typed);
    }
    if (rows) json_decref(rows);

    json_t *result = json_pack("{s:i,s:I,s:b,s:o,s:i}",
        "device_instance", (int)device_value,
        "item_count", (json_int_t)count,
        "used_rpm", use_rpm,
        "items", results,
        "remote_max_apdu", (int)entry->max_apdu);
    if (!result) {
        json_decref(results);
        *kind = "poll_batch_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build PollList response");
    }
    *kind = "poll_batch_result";
    return result;
}

static json_t *do_enumerate_point_objects(worker_t *w, json_t *payload,
                                          const char **kind)
{
    json_int_t device_value, timeout_value, offset_value, limit_value;
    if (!valid_point_object_enumeration_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        !intval(payload, "offset", &offset_value) ||
        offset_value < 0 || offset_value >= 4096 ||
        !intval(payload, "limit", &limit_value) ||
        limit_value < 1 || limit_value > 40 ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "point_object_enumeration_error";
        return error_payload("INVALID_POINT_DISCOVERY",
            "Expected device_instance, offset (0-based), limit (1..40), and configured timeout_ms");
    }

    const discovery_entry_t *entry = NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "point_object_enumeration_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "The discovered Device Instance has conflicting BACnet source addresses");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "point_object_enumeration_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Point discovery requires one unambiguous I-Am source address for the Device Instance");
    }

    /* Niagara chooses the normal Learn RPM path from the Device object's
     * Protocol_Services_Supported bit string. Service bit numbers are zero-based. */
    json_t *services_value = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_PROTOCOL_SERVICES_SUPPORTED,
        BACNET_ARRAY_ALL, (unsigned)timeout_value);
    json_t *services_bits = services_value
        ? json_object_get(services_value, "value") : NULL;
    int rpm_supported = 0;
    if (json_is_array(services_bits) &&
        json_array_size(services_bits) > SERVICE_SUPPORTED_READ_PROP_MULTIPLE) {
        json_t *rpm_bit = json_array_get(services_bits,
            SERVICE_SUPPORTED_READ_PROP_MULTIPLE);
        rpm_supported = json_is_true(rpm_bit);
    }
    if (services_value) json_decref(services_value);

    json_t *count_value = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_OBJECT_LIST, 0u, (unsigned)timeout_value);
    json_t *count_json = count_value ? json_object_get(count_value, "value") : NULL;
    if (!count_value || !json_is_integer(count_json)) {
        if (count_value) json_decref(count_value);
        *kind = "point_object_enumeration_error";
        return error_payload("OBJECT_LIST_COUNT_READ_FAILED",
            "Niagara Point Manager requires a valid Device Object_List array count");
    }
    json_int_t object_count_value = json_integer_value(count_json);
    json_decref(count_value);
    if (object_count_value < 0 || object_count_value > 4096) {
        *kind = "point_object_enumeration_error";
        return error_payload("OBJECT_LIST_COUNT_OUT_OF_RANGE",
            "Device Object_List count must be between 0 and the bounded 4096-object worker limit");
    }

    if (offset_value > object_count_value) {
        *kind = "point_object_enumeration_error";
        return error_payload("POINT_DISCOVERY_OFFSET_OUT_OF_RANGE",
            "Object_List page offset must not exceed the current object count");
    }
    json_int_t page_count_value = object_count_value - offset_value;
    if (page_count_value > limit_value) page_count_value = limit_value;
    json_int_t page_end_index = offset_value + page_count_value;
    json_t *objects = json_array();
    if (!objects) {
        *kind = "point_object_enumeration_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate BACnet Object_List page");
    }
    for (json_int_t index = offset_value + 1; index <= page_end_index; ++index) {
        json_t *object_value = read_object_property(entry, OBJECT_DEVICE,
            entry->device_instance, PROP_OBJECT_LIST,
            (BACNET_ARRAY_INDEX)index, (unsigned)timeout_value);
        json_t *identifier = object_value ? json_object_get(object_value, "value") : NULL;
        json_t *type_value = json_is_object(identifier)
            ? json_object_get(identifier, "object_type") : NULL;
        json_t *instance_value = json_is_object(identifier)
            ? json_object_get(identifier, "instance") : NULL;
        if (!object_value || !json_is_integer(type_value) ||
            !json_is_integer(instance_value) ||
            json_integer_value(type_value) < 0 ||
            json_integer_value(type_value) >= MAX_BACNET_OBJECT_TYPE ||
            json_integer_value(instance_value) < 0 ||
            json_integer_value(instance_value) > BACNET_MAX_INSTANCE) {
            if (object_value) json_decref(object_value);
            json_decref(objects);
            *kind = "point_object_enumeration_error";
            return json_pack("{s:s,s:I,s:I}",
                "code", "OBJECT_LIST_ELEMENT_READ_FAILED",
                "array_index", (json_int_t)index,
                "object_count", object_count_value);
        }
        json_t *item = json_object();
        int item_ok = item != NULL;
        if (item_ok) item_ok = json_object_set_new(item, "object_type",
            json_integer(json_integer_value(type_value))) == 0;
        if (item_ok) item_ok = json_object_set_new(item, "object_instance",
            json_integer(json_integer_value(instance_value))) == 0;
        if (item_ok) item_ok = json_object_set_new(item, "array_index",
            json_integer(index)) == 0;
        if (item_ok) {
            item_ok = json_object_set_new(item, "typed_value", object_value) == 0;
            object_value = NULL; /* set_new consumes the reference */
        }
        if (object_value) json_decref(object_value);
        if (!item_ok || json_array_append(objects, item) != 0) {
            if (item) json_decref(item);
            json_decref(objects);
            *kind = "point_object_enumeration_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet Object_List element");
        }
        json_decref(item);
    }

    json_t *result = json_object();
    int segmentation_transmit_supported =
        entry->segmentation == SEGMENTATION_BOTH ||
        entry->segmentation == SEGMENTATION_TRANSMIT;
    avic_bacnet_rpm_plan rpm_plan;
    if (!avic_bacnet_rpm_plan_create(
            rpm_supported != 0, segmentation_transmit_supported != 0,
            MAX_APDU, entry->max_apdu, &rpm_plan)) {
        json_decref(objects);
        if (result) json_decref(result);
        *kind = "point_object_enumeration_error";
        return error_payload("INVALID_APDU_NEGOTIATION",
            "BACnet local and remote maximum APDU values must be non-zero");
    }
    const char *rpm_mode =
        rpm_plan.mode == AVIC_BACNET_RPM_INDIVIDUAL_READ_PROPERTY
            ? "individual_read_property"
            : (rpm_plan.mode == AVIC_BACNET_RPM_SEGMENTED_RESPONSE_SINGLE_THEN_GROUPED
                ? "segmented_response_single_then_grouped" : "grouped");
    const char *object_name_strategy = "unavailable";
    json_t *object_names = read_object_names(entry, objects,
        rpm_supported, segmentation_transmit_supported, MAX_APDU,
        (unsigned)timeout_value, &object_name_strategy);
    if (!object_names) {
        json_decref(objects);
        if (result) json_decref(result);
        *kind = "point_object_enumeration_error";
        return error_payload("OBJECT_NAME_DISCOVERY_FAILED",
            "Niagara Object_Name phase could not produce a complete result set");
    }
    const char *required_properties_strategy = "unavailable";
    json_t *object_properties = read_learn_discovery_properties(entry, objects,
        rpm_supported, segmentation_transmit_supported, MAX_APDU,
        (unsigned)timeout_value, &required_properties_strategy);
    if (!object_properties) {
        json_decref(object_names);
        json_decref(objects);
        if (result) json_decref(result);
        *kind = "point_object_enumeration_error";
        return error_payload("REQUIRED_PROPERTY_DISCOVERY_FAILED",
            "Niagara required-property Learn phase could not produce a complete result set");
    }
    if (!result ||
        json_object_set_new(result, "stage", json_string("object_list")) != 0 ||
        json_object_set_new(result, "device_instance", json_integer(device_value)) != 0 ||
        json_object_set_new(result, "object_count", json_integer(object_count_value)) != 0 ||
        json_object_set_new(result, "offset", json_integer(offset_value)) != 0 ||
        json_object_set_new(result, "limit", json_integer(limit_value)) != 0 ||
        json_object_set_new(result, "page_count", json_integer(page_count_value)) != 0 ||
        json_object_set_new(result, "has_more", json_boolean(page_end_index < object_count_value)) != 0 ||
        json_object_set_new(result, "next_offset", json_integer(page_end_index)) != 0 ||
        json_object_set_new(result, "objects", objects) != 0 ||
        json_object_set_new(result, "read_property_multiple_supported",
            json_boolean(rpm_supported)) != 0 ||
        json_object_set_new(result, "segmentation_transmit_supported",
            json_boolean(segmentation_transmit_supported)) != 0 ||
        json_object_set_new(result, "remote_max_apdu",
            json_integer(entry->max_apdu)) != 0 ||
        json_object_set_new(result, "local_max_apdu",
            json_integer(MAX_APDU)) != 0 ||
        json_object_set_new(result, "negotiated_max_apdu",
            json_integer(rpm_plan.negotiated_max_apdu)) != 0 ||
        json_object_set_new(result, "rpm_initial_group_size",
            json_integer(rpm_plan.initial_group_size)) != 0 ||
        json_object_set_new(result, "rpm_plan_mode", json_string(rpm_mode)) != 0 ||
         json_object_set_new(result, "segmented_ack_reassembled_count",
             json_integer(avic_bacnet_segmented_ack_reassembled_count())) != 0 ||
        json_object_set_new(result, "object_name_strategy",
            json_string(object_name_strategy)) != 0 ||
        json_object_set_new(result, "object_names", object_names) != 0 ||
        json_object_set_new(result, "learn_properties_strategy",
            json_string(required_properties_strategy)) != 0 ||
        json_object_set_new(result, "object_properties", object_properties) != 0 ||
        json_object_set_new(result, "complete", json_true()) != 0) {
        if (result) json_decref(result);
        else json_decref(objects);
        *kind = "point_object_enumeration_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build complete BACnet Object_List result");
    }
    *kind = "point_object_enumeration_result";
    return result;
}

/* Selected-point Discover: Niagara first requests property ALL (8) through
 * RPM. If the device rejects ALL or returns property 8, use XML r=true
 * required-property IDs individually. */
static json_t *do_discover_point_properties(
    worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, type_value, instance_value, timeout_value;
    if (!valid_point_property_discovery_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_type", &type_value) ||
        type_value < 0 || type_value >= MAX_BACNET_OBJECT_TYPE ||
        !intval(payload, "object_instance", &instance_value) ||
        instance_value < 0 || instance_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "point_property_discovery_error";
        return error_payload("INVALID_POINT_PROPERTY_DISCOVERY",
            "Expected device_instance, object_type, object_instance and configured timeout_ms");
    }

    const avic_bacnet_object_type_metadata *metadata =
        avic_bacnet_object_type_metadata_find((uint32_t)type_value);
    if (!metadata || metadata->required_property_count == 0u) {
        *kind = "point_property_discovery_error";
        return error_payload("OBJECT_TYPE_METADATA_NOT_FOUND",
            "Niagara required-property metadata is unavailable for this BACnet object type");
    }

    const discovery_entry_t *entry = NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "point_property_discovery_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "The discovered Device Instance has conflicting BACnet source addresses");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "point_property_discovery_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Selected-point discovery requires one unambiguous I-Am source address");
    }

    json_t *services_value = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_PROTOCOL_SERVICES_SUPPORTED,
        BACNET_ARRAY_ALL, (unsigned)timeout_value);
    json_t *services_bits = services_value
        ? json_object_get(services_value, "value") : NULL;
    int rpm_supported = 0;
    if (json_is_array(services_bits) &&
        json_array_size(services_bits) > SERVICE_SUPPORTED_READ_PROP_MULTIPLE) {
        rpm_supported = json_is_true(json_array_get(
            services_bits, SERVICE_SUPPORTED_READ_PROP_MULTIPLE));
    }
    if (services_value) json_decref(services_value);

    json_t *properties = NULL;
    const char *strategy = "required_property_read_property";
    if (rpm_supported) {
        properties = read_object_all_properties_rpm(
            entry, (uint32_t)type_value, (uint32_t)instance_value,
            (unsigned)timeout_value);
        if (properties) strategy = "rpm_all";
        else strategy = "required_property_read_property_fallback";
    } else {
        strategy = "required_property_read_property";
    }

    if (!properties) {
        properties = json_array();
        if (!properties) {
            *kind = "point_property_discovery_error";
            return error_payload("OUT_OF_MEMORY", "Unable to allocate point property result");
        }
        for (size_t i = 0; i < metadata->required_property_count; ++i) {
            uint32_t property_id = metadata->required_property_ids[i];
            int duplicate = 0;
            for (size_t j = 0; j < i; ++j) {
                if (metadata->required_property_ids[j] == property_id) {
                    duplicate = 1;
                    break;
                }
            }
            if (duplicate) continue;
            json_t *value = read_object_property(entry, (uint32_t)type_value,
                (uint32_t)instance_value, property_id, BACNET_ARRAY_ALL,
                (unsigned)timeout_value);
            json_t *object = json_pack("{s:i,s:I}",
                "object_type", (int)type_value,
                "object_instance", instance_value);
            json_t *record = json_pack("{s:o,s:i,s:I,s:s}",
                "object", object,
                "property_id", (int)property_id,
                "array_index", (json_int_t)BACNET_ARRAY_ALL,
                "status", value ? "success" : "read_error");
            if (record && value) {
                if (json_object_set_new(record, "typed_value", value) != 0) {
                    json_decref(record);
                    json_decref(properties);
                    *kind = "point_property_discovery_error";
                    return error_payload("OUT_OF_MEMORY", "Unable to append typed property value");
                }
            } else if (value) {
                json_decref(value);
            }
            if (!record || json_array_append(properties, record) != 0) {
                if (record) json_decref(record);
                json_decref(properties);
                *kind = "point_property_discovery_error";
                return error_payload("OUT_OF_MEMORY", "Unable to append required property row");
            }
            json_decref(record);
        }
    }

    /* Enrich every returned property with the exact Niagara PropertyInfo
     * contract (ASN type, Niagara type, facet flag/control, enum and array
     * metadata). This is metadata only; it never changes the wire value. */
    for (size_t i = 0; i < json_array_size(properties); ++i) {
        json_t *record = json_array_get(properties, i);
        json_t *property_id_value = json_object_get(record, "property_id");
        if (!json_is_integer(property_id_value)) continue;
        json_int_t property_id = json_integer_value(property_id_value);
        if (property_id < 0) continue;
        const avic_bacnet_property_metadata *property_metadata =
            avic_bacnet_property_metadata_find((uint32_t)type_value,
                (uint32_t)property_id);
        if (!property_metadata) continue;
        json_t *metadata_row = json_pack("{s:s,s:i,s:s,s:b,s:b,s:b,s:s,s:i,s:b,s:s,s:i}",
            "name", property_metadata->name,
            "asn_type", property_metadata->asn_type,
            "niagara_type", property_metadata->type,
            "required", property_metadata->required != 0u,
            "extensible", property_metadata->extensible != 0u,
            "facet", property_metadata->facet != 0u,
            "facet_control", property_metadata->facet_control,
            "array_size", property_metadata->array_size,
            "is_array", property_metadata->asn_type == -2,
            "bit_string_name", property_metadata->bit_string_name,
            "priority", property_metadata->priority);
        if (!metadata_row ||
            json_object_set_new(record, "property_metadata", metadata_row) != 0) {
            if (metadata_row) json_decref(metadata_row);
            json_decref(properties);
            *kind = "point_property_discovery_error";
            return error_payload("OUT_OF_MEMORY",
                "Unable to attach Niagara PropertyInfo metadata");
        }
        json_object_set_new(record, "facet_eligible",
            json_boolean(strcmp(property_metadata->facet_control, "no") != 0));
    }

    json_t *result = json_pack("{s:i,s:I,s:s,s:o,s:s}",
        "object_type", (int)type_value,
        "object_instance", instance_value,
        "metadata_name", metadata->name,
        "properties", properties,
        "strategy", strategy);
    if (!result) {
        json_decref(properties);
        *kind = "point_property_discovery_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build selected-point Discover result");
    }
    *kind = "point_property_discovery_result";
    return result;
}


typedef struct {
    uint32_t property_id;
    const char *name;
} bacnet_facet_property_t;

static size_t bacnet_facet_properties_for_type(
    uint32_t object_type, bacnet_facet_property_t properties[4])
{
    static const bacnet_facet_property_t analog[] = {
        {106u, "resolution"}, {69u, "min"}, {65u, "max"}, {117u, "units"}
    };
    static const bacnet_facet_property_t binary[] = {
        {4u, "trueText"}, {46u, "falseText"}
    };
    static const bacnet_facet_property_t multistate[] = {
        {110u, "stateText"}
    };
    const bacnet_facet_property_t *source = NULL;
    size_t count = 0u;
    switch (object_type) {
        case 0u: case 1u: case 2u: case 45u: case 46u: case 48u:
            source = analog; count = sizeof(analog) / sizeof(analog[0]); break;
        case 3u: case 4u: case 5u:
            source = binary; count = sizeof(binary) / sizeof(binary[0]); break;
        case 13u: case 14u: case 19u:
            source = multistate; count = sizeof(multistate) / sizeof(multistate[0]); break;
        default: return 0u;
    }
    memcpy(properties, source, count * sizeof(*properties));
    return count;
}

/* Shared target validation for Niagara's separate Discover Facets and
 * Check Priority Array actions. */
static int resolve_point_target(
    worker_t *w, json_t *payload, const char **kind,
    const discovery_entry_t **entry, uint32_t *object_type,
    uint32_t *object_instance, unsigned *timeout_ms, json_t **error)
{
    json_int_t device_value, type_value, instance_value, timeout_value;
    *entry = NULL;
    *error = NULL;
    if (!valid_point_property_discovery_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_type", &type_value) ||
        type_value < 0 || type_value >= MAX_BACNET_OBJECT_TYPE ||
        !intval(payload, "object_instance", &instance_value) ||
        instance_value < 0 || instance_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "point_property_discovery_error";
        *error = error_payload("INVALID_POINT_PROPERTY_DISCOVERY",
            "Expected device_instance, object_type, object_instance and configured timeout_ms");
        return 0;
    }
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (*entry) {
                *kind = "point_property_discovery_error";
                *error = error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "The discovered Device Instance has conflicting BACnet source addresses");
                return 0;
            }
            *entry = &discovery_entries[i];
        }
    }
    if (!*entry || (*entry)->address_conflict) {
        *kind = "point_property_discovery_error";
        *error = error_payload("DEVICE_NOT_UNIQUE",
            "Selected-point discovery requires one unambiguous I-Am source address");
        return 0;
    }
    *object_type = (uint32_t)type_value;
    *object_instance = (uint32_t)instance_value;
    *timeout_ms = (unsigned)timeout_value;
    return 1;
}

static uint32_t next_history_sequence(uint32_t sequence)
{
    return sequence == UINT32_MAX ? 1u : sequence + 1u;
}

static json_t *history_record_json(const BACNET_LOG_RECORD *record,
                                    uint32_t sequence)
{
    if (!record) return NULL;
    json_t *datum = NULL;
    switch (record->tag) {
        case 0: datum = json_integer(record->log_datum.log_status); break;
        case 1: datum = json_boolean(record->log_datum.boolean_value != 0u); break;
        case 2:
            if (isfinite(record->log_datum.real_value))
                datum = json_real(record->log_datum.real_value);
            break;
        case 3: datum = json_integer((json_int_t)record->log_datum.enumerated_value); break;
        case 4: datum = json_integer((json_int_t)record->log_datum.unsigned_value); break;
        case 5: datum = json_integer((json_int_t)record->log_datum.integer_value); break;
        case 6: {
            datum = json_array();
            if (datum) {
                for (uint8_t bit = 0; bit < record->log_datum.bitstring_value.bits_used; ++bit) {
                    unsigned byte_index = bit / 8u;
                    unsigned bit_index = bit % 8u;
                    int set = byte_index < BACNET_LOG_DATUM_BITSTRING_BYTES_MAX &&
                        (record->log_datum.bitstring_value.value[byte_index] &
                            (uint8_t)(0x80u >> bit_index)) != 0u;
                    if (json_array_append_new(datum, json_boolean(set)) != 0) {
                        json_decref(datum);
                        datum = NULL;
                        break;
                    }
                }
            }
            break;
        }
        case 7: datum = json_null(); break;
        case 8:
            datum = json_pack("{s:i,s:i}",
                "error_class", (int)record->log_datum.failure.error_class,
                "error_code", (int)record->log_datum.failure.error_code);
            break;
        case 9:
            if (isfinite(record->log_datum.time_change))
                datum = json_real(record->log_datum.time_change);
            break;
        case 10:
            datum = json_pack("{s:s}", "unsupported", "BACnet Log Datum ANY");
            break;
        default: break;
    }
    if (!datum) return NULL;
    json_t *timestamp = json_pack("{s:i,s:i,s:i,s:i,s:i,s:i,s:i,s:i}",
        "year", (int)record->timestamp.date.year,
        "month", (int)record->timestamp.date.month,
        "day", (int)record->timestamp.date.day,
        "weekday", (int)record->timestamp.date.wday,
        "hour", (int)record->timestamp.time.hour,
        "minute", (int)record->timestamp.time.min,
        "second", (int)record->timestamp.time.sec,
        "hundredths", (int)record->timestamp.time.hundredths);
    json_t *result = json_pack("{s:I,s:i,s:i,s:o,s:o}",
        "sequence", (json_int_t)sequence,
        "datum_tag", (int)record->tag,
        "status_flags", (int)record->status_flags,
        "timestamp", timestamp,
        "value", datum);
    if (!result) {
        if (timestamp) json_decref(timestamp);
        if (datum) json_decref(datum);
    }
    return result;
}

static int parse_history_reference_time(json_t *value, BACNET_DATE_TIME *out)
{
    static const char *const allowed[] = {
        "year", "month", "day", "hour", "minute", "second", "hundredths"
    };
    json_int_t year, month, day, hour, minute, second, hundredths;
    if (!out || !object_has_only_keys(value, allowed,
            sizeof(allowed) / sizeof(allowed[0])) ||
        !intval(value, "year", &year) ||
        !intval(value, "month", &month) ||
        !intval(value, "day", &day) ||
        !intval(value, "hour", &hour) ||
        !intval(value, "minute", &minute) ||
        !intval(value, "second", &second) ||
        !intval(value, "hundredths", &hundredths) ||
        year < 1900 || year > 2155 ||
        month < 1 || month > 12 ||
        day < 1 || day > 31 ||
        hour < 0 || hour > 23 ||
        minute < 0 || minute > 59 ||
        second < 0 || second > 59 ||
        hundredths < 0 || hundredths > 99) {
        return 0;
    }
    datetime_set_values(out, (uint16_t)year, (uint8_t)month, (uint8_t)day,
        (uint8_t)hour, (uint8_t)minute, (uint8_t)second,
        (uint8_t)hundredths);
    return datetime_is_valid(&out->date, &out->time) ? 1 : 0;
}

static json_t *do_read_history(worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_int_t device_value, type_value, instance_value, first_value, count_value, timeout_value;
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance",
        "first_sequence", "count", "timeout_ms", "range_mode", "reference_time"
    };
    json_t *error = NULL;
    json_t *mode_json = json_object_get(payload, "range_mode");
    json_t *reference_json = json_object_get(payload, "reference_time");
    const char *range_mode = json_is_string(mode_json)
        ? json_string_value(mode_json) : "sequence";
    int by_reference_time = range_mode && strcmp(range_mode, "time") == 0;
    BACNET_DATE_TIME reference_time = { 0 };
    if (!object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0])) ||
        !intval(payload, "device_instance", &device_value) ||
        !intval(payload, "object_type", &type_value) ||
        !intval(payload, "object_instance", &instance_value) ||
        !intval(payload, "first_sequence", &first_value) ||
        !intval(payload, "count", &count_value) ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        (mode_json != NULL && !json_is_string(mode_json)) ||
        (range_mode && strcmp(range_mode, "sequence") != 0 && !by_reference_time) ||
        (by_reference_time
            ? !parse_history_reference_time(reference_json, &reference_time)
            : (reference_json != NULL &&
                !parse_history_reference_time(reference_json, &reference_time))) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        (type_value != 20 && type_value != 27) ||
        instance_value < 0 || instance_value > BACNET_MAX_INSTANCE ||
        first_value < 1 || (uint64_t)first_value > UINT32_MAX ||
        count_value < 1 || count_value > 512 ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "history_read_error";
        return error_payload("INVALID_HISTORY_RANGE",
            "ReadRange requires TrendLog/TrendLogMultiple, a valid sequence fallback cursor, a valid optional reference-time range, 1..512 records and configured timeout");
    }

    json_t *target_payload = json_pack("{s:I,s:i,s:I,s:i}",
        "device_instance", device_value,
        "object_type", (int)type_value,
        "object_instance", instance_value,
        "timeout_ms", timeout_value);
    if (!target_payload) {
        *kind = "history_read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate history target scope");
    }
    int target_ok = resolve_point_target(w, target_payload, kind, &entry,
        &object_type, &object_instance, &timeout_ms, &error);
    json_decref(target_payload);
    if (!target_ok) {
        *kind = "history_read_error";
        return error;
    }

    history_target = entry->source;
    expected_history_object_type = object_type;
    expected_history_object_instance = object_instance;
    expected_history_item_limit = (uint32_t)count_value;
    requested_history_first_sequence = (uint32_t)first_value;
    history_first_sequence_fallback = 0;
    expected_history_by_time = by_reference_time;
    history_invoke_id = 0;
    history_state = 0;
    history_data_length = 0u;
    history_first_sequence = 0u;
    history_item_count = 0u;
    history_error_class = history_error_code = 0u;
    history_abort_reason = history_reject_reason = 0u;
    address_add(entry->device_instance,
        entry->max_apdu ? entry->max_apdu : MAX_APDU, &entry->source);
    address_set_device_TTL(entry->device_instance, 0u, true);

    BACNET_READ_RANGE_DATA request = { 0 };
    request.object_type = (BACNET_OBJECT_TYPE)object_type;
    request.object_instance = object_instance;
    request.object_property = PROP_LOG_BUFFER;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = by_reference_time ? RR_BY_TIME : RR_BY_SEQUENCE;
    if (by_reference_time) {
        request.Range.RefTime = reference_time;
    } else {
        request.Range.RefSeqNum = (uint32_t)first_value;
    }
    request.Count = (int32_t)count_value;
    history_invoke_id = Send_ReadRange_Request(entry->device_instance, &request);
    if (!history_invoke_id) {
        *kind = "history_read_error";
        return error_payload("READ_RANGE_SEND_FAILED",
            "BACnet stack could not allocate or send ReadRange");
    }

    uint64_t start_ms = 0, previous_ms = 0, now_ms = 0, maintenance_ms = 0;
    if (!monotonic_milliseconds(&start_ms)) {
        history_state = -6;
    } else {
        previous_ms = start_ms;
        while (history_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                history_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= (uint64_t)timeout_ms) break;
            uint64_t remaining = (uint64_t)timeout_ms - elapsed;
            uint16_t receive_timeout = (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = { 0 };
            uint8_t rx[MAX_MPDU] = { 0 };
            uint16_t received = worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0) dispatch_bacnet_network_npdu(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                history_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds((uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                worker_datalink_maintenance_timer();
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(history_invoke_id) && history_state == 0)
                history_state = -5;
        }
    }

    if (history_state != 1) {
        if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
            tsm_free_invoke_id(history_invoke_id);
        history_invoke_id = 0;
        *kind = "history_read_error";
        if (history_state == -2)
            return json_pack("{s:s,s:i,s:i}", "code", "BACNET_ERROR",
                "error_class", (int)history_error_class,
                "error_code", (int)history_error_code);
        if (history_state == -3)
            return json_pack("{s:s,s:i}", "code", "BACNET_ABORT",
                "abort_reason", (int)history_abort_reason);
        if (history_state == -4)
            return json_pack("{s:s,s:i}", "code", "BACNET_REJECT",
                "reject_reason", (int)history_reject_reason);
        if (history_state == -6)
            return error_payload("MONOTONIC_CLOCK_FAILED", "Unable to maintain ReadRange deadline");
        if (history_state == -5)
            return error_payload("BACNET_TSM_TIMEOUT", "ReadRange transaction timed out in TSM");
        return error_payload("BACNET_TIMEOUT_OR_MALFORMED_ACK",
            "No valid ReadRange ACK before configured deadline");
    }

    json_t *records = json_array();
    if (!records) {
        if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
            tsm_free_invoke_id(history_invoke_id);
        history_invoke_id = 0;
        *kind = "history_read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate history records");
    }
    size_t offset = 0u;
    uint32_t decoded_count = 0u;
    uint32_t record_sequence = history_first_sequence;
    while (offset < history_data_length) {
        BACNET_LOG_RECORD record = { 0 };
        int consumed = bacnet_log_record_decode(
            history_data + offset, history_data_length - offset, &record);
        if (consumed <= 0 || (size_t)consumed > history_data_length - offset ||
            decoded_count >= history_item_count) {
            json_decref(records);
            if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
                tsm_free_invoke_id(history_invoke_id);
            history_invoke_id = 0;
            *kind = "history_read_error";
            return error_payload("LOG_RECORD_DECODE_FAILED",
                "ReadRange returned malformed BACnetLogRecord sequence");
        }
        json_t *row = history_record_json(&record, record_sequence);
        if (!row || json_array_append_new(records, row) != 0) {
            if (row) json_decref(row);
            json_decref(records);
            if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
                tsm_free_invoke_id(history_invoke_id);
            history_invoke_id = 0;
            *kind = "history_read_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append decoded history record");
        }
        offset += (size_t)consumed;
        decoded_count++;
        record_sequence = next_history_sequence(record_sequence);
    }
    if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
        tsm_free_invoke_id(history_invoke_id);
    history_invoke_id = 0;
    if (decoded_count != history_item_count) {
        json_decref(records);
        *kind = "history_read_error";
        return error_payload("LOG_RECORD_COUNT_MISMATCH",
            "Decoded LogRecord count does not match ReadRange ItemCount");
    }
    int includes_last_item = bitstring_bit(&history_result_flags, 1);
    int more_items = bitstring_bit(&history_result_flags, 2);
    json_t *result = json_pack("{s:i,s:I,s:I,s:i,s:b,s:b,s:b,s:o}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "first_sequence", (json_int_t)history_first_sequence,
        "item_count", (int)history_item_count,
        "more_items", more_items != 0,
        "includes_last_item", includes_last_item != 0,
        "first_sequence_fallback", history_first_sequence_fallback != 0,
        "records", records);
    if (!result) {
        json_decref(records);
        *kind = "history_read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build ReadRange result");
    }
    *kind = "history_read_result";
    return result;
}

static int probe_priority_array(
    const discovery_entry_t *entry, uint32_t object_type,
    uint32_t object_instance, unsigned timeout_ms)
{
    uint8_t raw[MAX_VALUE_BYTES];
    size_t raw_length = 0u;
    /* Niagara BacnetDiscoveryUtil.checkForPriorityArray reads the
     * Priority_Array length at array index 0; a whole-array read is not
     * behaviorally equivalent and may fail on devices with large arrays. */
    return read_object_property_raw(entry, object_type, object_instance,
        87u, 0u, timeout_ms,
        raw, sizeof(raw), &raw_length);
}


/* Niagara ARRAY -> ELEMENT expansion. Index zero is the array length;
 * element rows retain their one-based BACnet array index. Each element is
 * isolated so one inaccessible element does not erase its siblings. */
static json_t *do_discover_point_array_elements(
    worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_t *error = NULL;
    json_int_t property_value;
    if (!valid_point_array_discovery_keys(payload) ||
        !intval(payload, "property_id", &property_value) ||
        property_value < 0 || property_value >= MAX_BACNET_PROPERTY_ID) {
        *kind = "point_array_elements_error";
        return error_payload("INVALID_POINT_ARRAY_DISCOVERY",
            "Expected a bounded BACnet property_id for ARRAY expansion");
    }
    /* Keep the shared point-target validator strict: its schema intentionally
     * excludes property_id. Build the exact selected-point scope for it. */
    json_t *target_payload = json_object();
    if (!target_payload ||
        json_object_set(target_payload, "device_instance",
            json_object_get(payload, "device_instance")) != 0 ||
        json_object_set(target_payload, "object_type",
            json_object_get(payload, "object_type")) != 0 ||
        json_object_set(target_payload, "object_instance",
            json_object_get(payload, "object_instance")) != 0 ||
        json_object_set(target_payload, "timeout_ms",
            json_object_get(payload, "timeout_ms")) != 0) {
        if (target_payload) json_decref(target_payload);
        *kind = "point_array_elements_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build BACnet array target scope");
    }
    int target_ok = resolve_point_target(w, target_payload, kind, &entry,
        &object_type, &object_instance, &timeout_ms, &error);
    json_decref(target_payload);
    if (!target_ok) {
        *kind = "point_array_elements_error";
        return error;
    }

    const avic_bacnet_property_metadata *array_metadata =
        avic_bacnet_property_metadata_find(object_type, (uint32_t)property_value);
    if (!array_metadata || array_metadata->asn_type != -2) {
        *kind = "point_array_elements_error";
        return error_payload("PROPERTY_NOT_ARRAY",
            "Niagara PropertyInfo does not classify the selected property as an array");
    }

    json_t *length_value = read_object_property(entry, object_type,
        object_instance, (uint32_t)property_value, 0u, timeout_ms);
    json_t *length_json = length_value ? json_object_get(length_value, "value") : NULL;
    if (!json_is_integer(length_json) ||
        json_integer_value(length_json) < 0 ||
        json_integer_value(length_json) > 1024) {
        if (length_value) json_decref(length_value);
        *kind = "point_array_elements_error";
        return error_payload("ARRAY_LENGTH_UNAVAILABLE",
            "BACnet array index 0 did not return a bounded unsigned element count");
    }
    json_int_t count = json_integer_value(length_json);
    json_decref(length_value);
    if (array_metadata->array_size >= 0 &&
        count != (json_int_t)array_metadata->array_size) {
        *kind = "point_array_elements_error";
        return error_payload("ARRAY_LENGTH_METADATA_MISMATCH",
            "BACnet array length does not match the fixed Niagara PropertyInfo size");
    }

    json_t *elements = json_array();
    if (!elements) {
        *kind = "point_array_elements_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate BACnet array element rows");
    }

    /* ReadPropertyMultiple is used only when the device advertises the
     * service in Protocol_Services_Supported. A failed RPM request falls
     * back to individual ReadProperty requests, matching Niagara's strategy. */
    json_t *services = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_PROTOCOL_SERVICES_SUPPORTED,
        BACNET_ARRAY_ALL, timeout_ms);
    json_t *service_bits = services ? json_object_get(services, "value") : NULL;
    int rpm_supported = json_is_array(service_bits) &&
        json_array_size(service_bits) > SERVICE_SUPPORTED_READ_PROP_MULTIPLE &&
        json_is_true(json_array_get(service_bits, SERVICE_SUPPORTED_READ_PROP_MULTIPLE));
    if (services) json_decref(services);

    json_t *rpm_objects = NULL;
    json_t *rpm_rows = NULL;
    if (rpm_supported && count > 0 &&
        count <= (json_int_t)BACNET_RPM_MAX_SPECS) {
        rpm_objects = json_array();
        if (rpm_objects) {
            for (json_int_t index = 1; index <= count; ++index) {
                json_t *spec = json_pack("{s:i,s:I,s:i,s:I}",
                    "object_type", (int)object_type,
                    "object_instance", (json_int_t)object_instance,
                    "property_id", (int)property_value,
                    "array_index", index);
                if (!spec || json_array_append_new(rpm_objects, spec) != 0) {
                    if (spec) json_decref(spec);
                    json_decref(rpm_objects);
                    rpm_objects = NULL;
                    break;
                }
            }
        }
        if (rpm_objects)
            rpm_rows = read_object_values_rpm_group(entry, rpm_objects,
                0u, (unsigned)count, timeout_ms, 3);
    }
    if (rpm_objects) json_decref(rpm_objects);
    int used_rpm = rpm_rows != NULL;

    for (json_int_t index = 1; index <= count; ++index) {
        json_t *value = NULL;
        const char *status = "read_error";
        if (rpm_rows) {
            json_t *rpm_row = json_array_get(rpm_rows, (size_t)(index - 1));
            json_t *typed = rpm_row ? json_object_get(rpm_row, "typed_value") : NULL;
            if (typed) {
                value = json_deep_copy(typed);
                status = value ? "success" : "decode_error";
            } else {
                status = "property_error";
            }
        } else {
            value = read_object_property(entry, object_type,
                object_instance, (uint32_t)property_value,
                (BACNET_ARRAY_INDEX)index, timeout_ms);
            if (value) status = "success";
        }
        json_t *row = json_pack("{s:i,s:I,s:i,s:s}",
            "object_type", (int)object_type,
            "object_instance", (json_int_t)object_instance,
            "array_index", index, "status", status);
        if (!row || (value &&
            json_object_set(row, "typed_value", value) != 0) ||
            json_array_append(elements, row) != 0) {
            if (row) json_decref(row);
            if (value) json_decref(value);
            if (rpm_rows) json_decref(rpm_rows);
            json_decref(elements);
            *kind = "point_array_elements_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet array element row");
        }
        if (value) json_decref(value);
        json_decref(row);
    }
    if (rpm_rows) json_decref(rpm_rows);
    const char *strategy = used_rpm ? "read_property_multiple" :
        (rpm_supported ? "read_property_fallback" : "read_property_per_element");
    json_t *result = json_pack("{s:i,s:I,s:i,s:I,s:o,s:s}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "property_id", (int)property_value,
        "element_count", count,
        "elements", elements,
        "strategy", strategy);
    if (!result) {
        json_decref(elements);
        *kind = "point_array_elements_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build BACnet array expansion result");
    }
    *kind = "point_array_elements_result";
    return result;
}

/* Mirrors BacnetDiscoveryUtil.getFacetProps/addFacet in bacnet-wb.jar.
 * Engineering units stay as the native enumerated ID until the Niagara
 * engineering-unit catalogue is ported; no guessed unit labels are emitted. */
static json_t *do_discover_point_facets(
    worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_t *error = NULL;
    if (!resolve_point_target(w, payload, kind, &entry,
            &object_type, &object_instance, &timeout_ms, &error)) return error;

    bacnet_facet_property_t facet_properties[4];
    size_t facet_count = bacnet_facet_properties_for_type(
        object_type, facet_properties);
    json_t *facets = json_array();
    if (!facets) {
        *kind = "point_facets_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate facet result");
    }
    json_t *resolution_value = NULL;
    for (size_t i = 0; i < facet_count; ++i) {
        uint32_t property_id = facet_properties[i].property_id;
        json_t *value = read_object_property(entry, object_type,
            object_instance, property_id, BACNET_ARRAY_ALL, timeout_ms);
        json_t *record = json_pack("{s:s,s:i,s:s}",
            "name", facet_properties[i].name,
            "property_id", (int)property_id,
            "status", value ? "success" : "read_error");
        if (!record || (value &&
            json_object_set(record, "typed_value", value) != 0)) {
            if (record) json_decref(record);
            if (value) json_decref(value);
            json_decref(facets);
            *kind = "point_facets_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet facet property");
        }
        if (property_id == 106u && value) resolution_value = json_incref(value);
        if (json_array_append_new(facets, record) != 0) {
            if (value) json_decref(value);
            json_decref(facets);
            if (resolution_value) json_decref(resolution_value);
            *kind = "point_facets_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet facet row");
        }
        if (value) json_decref(value);
    }

    int has_priority_facet =
        object_type == 2u || object_type == 5u || object_type == 19u;
    if (has_priority_facet) {
        int priority_supported = probe_priority_array(
            entry, object_type, object_instance, timeout_ms);
        json_t *priority = json_pack("{s:s,s:i,s:s,s:b,s:b}",
            "name", "priPV", "property_id", 87,
            "status", "success", "value", priority_supported,
            "read_succeeded", priority_supported);
        if (!priority || json_array_append_new(facets, priority) != 0) {
            if (priority) json_decref(priority);
            json_decref(facets);
            *kind = "point_facets_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append Priority_Array facet");
        }
    }

    if (resolution_value) {
        json_t *raw = json_object_get(resolution_value, "value");
        if (json_is_number(raw)) {
            double resolution = json_number_value(raw);
            if (resolution > 0.0 && isfinite(resolution)) {
                int precision = (int)ceil(-log10(resolution) - 1.0e-6);
                if (precision > 7) precision = 7;
                json_t *derived = json_pack("{s:s,s:i,s:s,s:i,s:b}",
                    "name", "precision", "source_property_id", 106,
                    "status", "success", "value", precision, "derived", 1);
                if (!derived || json_array_append_new(facets, derived) != 0) {
                    if (derived) json_decref(derived);
                    json_decref(resolution_value);
                    json_decref(facets);
                    *kind = "point_facets_error";
                    return error_payload("OUT_OF_MEMORY", "Unable to append derived precision facet");
                }
            }
        }
        json_decref(resolution_value);
    }

    json_t *result = json_pack("{s:i,s:I,s:o,s:i}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "facets", facets,
        "facet_property_count", (int)(facet_count + (has_priority_facet ? 1u : 0u)));
    if (!result) {
        json_decref(facets);
        *kind = "point_facets_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build BACnet facet result");
    }
    *kind = "point_facets_result";
    return result;
}

/* Niagara's checkForPriorityArray is a successful ReadProperty(87) probe;
 * it does not inspect the active priority slots. */
static json_t *do_check_point_priority_array(
    worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_t *error = NULL;
    if (!resolve_point_target(w, payload, kind, &entry,
            &object_type, &object_instance, &timeout_ms, &error)) return error;

    /* Niagara probes Priority_Array with ReadProperty(property=87,index=0).
     * Only BACnet's explicit PROPERTY/UNKNOWN_PROPERTY Error confirms that
     * the property is absent. Timeout, access-denied, abort, reject, malformed
     * response and every other failure remain unknown and fail closed. */
    int supported = probe_priority_array(
        entry, object_type, object_instance, timeout_ms);
    const char *state = supported ? "present"
        : (read_error_class == ERROR_CLASS_PROPERTY &&
           read_error_code == ERROR_CODE_UNKNOWN_PROPERTY)
            ? "absent" : "unknown";
    json_t *result = json_pack("{s:i,s:I,s:i,s:s,s:b,s:s,s:i,s:i}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "property_id", 87,
        "strategy", "read_property_probe",
        "supported", supported,
        "state", state,
        "error_class", (int)read_error_class,
        "error_code", (int)read_error_code);
    if (!result) {
        *kind = "point_priority_array_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build Priority_Array probe result");
    }
    *kind = "point_priority_array_result";
    return result;
}

static int valid_heartbeat_nonce(json_t *nonce) {
    if (!json_is_string(nonce)) return 0;
    const char *value=json_string_value(nonce);
    size_t length=json_string_length(nonce);
    if(!value||length==0||length>64||strlen(value)!=length)return 0;
    for(size_t i=0;i<length;i++){
        char ch=value[i];
        if(!((ch>='a'&&ch<='z')||(ch>='A'&&ch<='Z')||(ch>='0'&&ch<='9')||ch=='-'||ch=='_'))return 0;
    }
    return 1;
}
static int bacnet_initiation_blocked(void)
{
    return dcc_communication_disabled()
        || dcc_communication_initiation_disabled();
}


/* Device Manager TimeSynchronization is an explicit Supervisor command.
 * The worker never chooses the clock source or broadcast scope implicitly. */
static int send_device_time_synchronization(
    worker_t *worker, const char *mode, const char *scope)
{
    time_t now = time(NULL);
    struct tm broken_down;
    BACNET_DATE date = { 0 };
    BACNET_TIME time_value = { 0 };
    BACNET_ADDRESS destination = { 0 };
    BACNET_NPDU_DATA npdu_data = { 0 };
    uint8_t apdu[MAX_NPDU];
    int apdu_length;
    int sent;

    if (worker == NULL || now == (time_t)-1 || !mode || !scope ||
        (strcmp(mode, "local") != 0 && strcmp(mode, "utc") != 0) ||
        (strcmp(scope, "local_network_ports") != 0 &&
         strcmp(scope, "global_broadcast") != 0) ||
        !dcc_communication_enabled()) {
        return 0;
    }

#ifdef _WIN32
    if ((strcmp(mode, "utc") == 0
            ? gmtime_s(&broken_down, &now)
            : localtime_s(&broken_down, &now)) != 0) {
        return 0;
    }
#else
    if (!(strcmp(mode, "utc") == 0
            ? gmtime_r(&now, &broken_down)
            : localtime_r(&now, &broken_down))) {
        return 0;
    }
#endif

    if (broken_down.tm_year < 0 || broken_down.tm_year > 254 ||
        broken_down.tm_mon < 0 || broken_down.tm_mon > 11 ||
        broken_down.tm_mday < 1 || broken_down.tm_mday > 31 ||
        broken_down.tm_hour < 0 || broken_down.tm_hour > 23 ||
        broken_down.tm_min < 0 || broken_down.tm_min > 59 ||
        broken_down.tm_sec < 0 || broken_down.tm_sec > 59) {
        return 0;
    }

    date.year = (uint16_t)(broken_down.tm_year + 1900);
    date.month = (uint8_t)(broken_down.tm_mon + 1);
    date.day = (uint8_t)broken_down.tm_mday;
    date.wday = (uint8_t)(broken_down.tm_wday == 0
        ? 7 : broken_down.tm_wday);
    time_value.hour = (uint8_t)broken_down.tm_hour;
    time_value.min = (uint8_t)broken_down.tm_min;
    time_value.sec = (uint8_t)broken_down.tm_sec;
    time_value.hundredths = 0u;

    if (strcmp(scope, "local_network_ports") == 0) {
        /* DNET 0 with an empty DADR is a local-network broadcast.
         * datalink_get_broadcast_address() is global (DNET 0xFFFF). */
        memset(&destination, 0, sizeof(destination));
    } else {
        /* DNET 0xFFFF with an empty DADR is BACnet global broadcast. */
        destination.net = BACNET_BROADCAST_NETWORK;
        destination.len = 0u;
    }

    npdu_encode_npdu_data(&npdu_data, false, MESSAGE_PRIORITY_NORMAL);
    if (strcmp(mode, "utc") == 0) {
        apdu_length = timesync_utc_encode_apdu(
            apdu, &date, &time_value);
    } else {
        apdu_length = timesync_encode_apdu(
            apdu, &date, &time_value);
    }
    if (apdu_length <= 0 || (size_t)apdu_length > sizeof(apdu))
        return 0;
    if (strcmp(scope, "local_network_ports") == 0) {
        sent = avic_bacnet_network_layer_send_local_broadcast_all_ports(
            &worker->network_layer, &npdu_data, apdu,
            (unsigned)apdu_length);
    } else {
        sent = avic_bacnet_network_layer_send(
            &worker->network_layer, &destination, &npdu_data,
            apdu, (unsigned)apdu_length);
    }
    return sent > 0;
}

static int change_device_id_probe(
    worker_t *worker, uint32_t target_instance, unsigned timeout_ms)
{
    discovery_entry_t saved_entries[BACNET_DISCOVERY_MAX];
    unsigned saved_count = discovery_count;
    unsigned saved_limit = discovery_limit;
    uint32_t saved_low = discovery_low, saved_high = discovery_high;
    int saved_overflow = discovery_overflow;
    uint64_t start_ms = 0u, previous_ms = 0u, now_ms = 0u;
    uint64_t maintenance_ms = 0u;

    memcpy(saved_entries, discovery_entries, sizeof(saved_entries));
    memset(discovery_entries, 0, sizeof(discovery_entries));
    discovery_count = 0u;
    discovery_limit = BACNET_DISCOVERY_MAX;
    discovery_low = target_instance;
    discovery_high = target_instance;
    discovery_overflow = 0;
    if (!worker_send_whois_all_ports(
            worker, target_instance, target_instance)) {
        memcpy(discovery_entries, saved_entries, sizeof(saved_entries));
        discovery_count = saved_count;
        discovery_limit = saved_limit;
        discovery_low = saved_low;
        discovery_high = saved_high;
        discovery_overflow = saved_overflow;
        return 0;
    }

    int clock_ok = monotonic_milliseconds(&start_ms);
    previous_ms = start_ms;
    while (clock_ok && discovery_count == 0u && !discovery_overflow) {
        if (!monotonic_milliseconds(&now_ms) ||
            now_ms < start_ms || now_ms < previous_ms) {
            clock_ok = 0;
            break;
        }
        uint64_t elapsed = now_ms - start_ms;
        if (elapsed >= timeout_ms) break;
        uint64_t remaining = timeout_ms - elapsed;
        uint16_t receive_timeout =
            (uint16_t)(remaining < 100u ? remaining : 100u);
        BACNET_ADDRESS source = {0};
        uint8_t rx[MAX_MPDU] = {0};
        uint16_t received =
            worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
        if (received > 0u) dispatch_bacnet_network_npdu(&source, rx, received);
        if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
            clock_ok = 0;
            break;
        }
        uint64_t delta_ms = now_ms - previous_ms;
        tsm_timer_milliseconds(
            (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
        maintenance_ms += delta_ms;
        while (maintenance_ms >= 1000u) {
            worker_datalink_maintenance_timer();
            maintenance_ms -= 1000u;
        }
        previous_ms = now_ms;
    }

    int available = clock_ok && discovery_count == 0u && !discovery_overflow;
    memcpy(discovery_entries, saved_entries, sizeof(saved_entries));
    discovery_count = saved_count;
    discovery_limit = saved_limit;
    discovery_low = saved_low;
    discovery_high = saved_high;
    discovery_overflow = saved_overflow;
    return available;
}

static int change_device_id_write(
    const discovery_entry_t *entry,
    uint32_t new_instance,
    unsigned timeout_ms,
    unsigned *error_class,
    unsigned *error_code,
    unsigned *abort_reason,
    unsigned *reject_reason)
{
    uint8_t encoded[8] = {0};
    BACNET_APPLICATION_DATA_VALUE object_identifier = {0};
    int encoded_length;
    if (!entry || !error_class || !error_code ||
        !abort_reason || !reject_reason) return 0;

    object_identifier.tag = BACNET_APPLICATION_TAG_OBJECT_ID;
    object_identifier.type.Object_Id.type = OBJECT_DEVICE;
    object_identifier.type.Object_Id.instance = new_instance;
    encoded_length = bacapp_encode_data(encoded, &object_identifier);
    if (encoded_length <= 0 || (size_t)encoded_length > sizeof(encoded))
        return 0;

    BACNET_ADDRESS destination = entry->source;
    write_target = entry->source;
    write_state = 0;
    write_invoke_id = 0;
    write_error_class = write_error_code = write_abort_reason = write_reject_reason = 0;
    address_add(entry->device_instance,
        entry->max_apdu ? entry->max_apdu : MAX_APDU, &entry->source);
    address_set_device_TTL(entry->device_instance, 0u, true);
    write_invoke_id = Send_Write_Property_Request_Data_Address(
        &destination,
        (uint16_t)(entry->max_apdu ? entry->max_apdu : MAX_APDU),
        OBJECT_DEVICE,
        entry->device_instance,
        PROP_OBJECT_IDENTIFIER,
        encoded,
        encoded_length,
        0u,
        BACNET_ARRAY_ALL);
    if (!write_invoke_id) return 0;

    uint64_t start_ms = 0u, previous_ms = 0u, now_ms = 0u;
    uint64_t maintenance_ms = 0u;
    if (!monotonic_milliseconds(&start_ms)) {
        write_state = -6;
    } else {
        previous_ms = start_ms;
        while (write_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                write_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= timeout_ms) break;
            uint64_t remaining = timeout_ms - elapsed;
            uint16_t receive_timeout =
                (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = {0};
            uint8_t rx[MAX_MPDU] = {0};
            uint16_t received =
                worker_datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0u) dispatch_bacnet_network_npdu(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                write_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds(
                (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                worker_datalink_maintenance_timer();
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(write_invoke_id) && write_state == 0)
                write_state = -5;
        }
    }

    int acknowledged = write_state == 1;
    if (write_invoke_id && !tsm_invoke_id_free(write_invoke_id))
        tsm_free_invoke_id(write_invoke_id);
    write_invoke_id = 0;
    *error_class = write_error_class;
    *error_code = write_error_code;
    *abort_reason = write_abort_reason;
    *reject_reason = write_reject_reason;
    return acknowledged;
}

/* Execute Niagara's preflight-before-write sequence. The response contains
 * only readback-confirmed changes; a failed item is marked for reconciliation
 * because a lost BACnet ACK cannot prove that the remote device stayed put. */
static json_t *do_change_device_ids(worker_t *w, json_t *payload, const char **kind)
{
    json_t *current = json_object_get(payload, "current_device_instances");
    json_t *targets = json_object_get(payload, "new_device_instances");
    json_int_t timeout_value = 0;
    json_t *changed = NULL;
    discovery_entry_t *entries[ BACNET_DISCOVERY_MAX ] = {0};
    uint32_t target_ids[BACNET_DISCOVERY_MAX] = {0};
    size_t count;

    if (!json_is_object(payload) ||
        json_object_size(payload) != 3u ||
        !json_is_array(current) || !json_is_array(targets) ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100u || timeout_value > 30000u ||
        (unsigned)timeout_value != 5000u) {
        *kind = "change_device_ids_error";
        return error_payload("INVALID_CHANGE_DEVICE_IDS",
            "Expected current_device_instances, new_device_instances and timeout_ms=5000");
    }
    count = json_array_size(current);
    if (count == 0u || count > BACNET_DISCOVERY_MAX ||
        json_array_size(targets) != count) {
        *kind = "change_device_ids_error";
        return error_payload("INVALID_CHANGE_DEVICE_ID_BATCH",
            "Change Device ID requires equally sized non-empty batches within the Worker limit");
    }

    for (size_t i = 0; i < count; ++i) {
        json_t *old_value = json_array_get(current, i);
        json_t *new_value = json_array_get(targets, i);
        if (!json_is_integer(old_value) || !json_is_integer(new_value) ||
            json_integer_value(old_value) < 0 ||
            json_integer_value(old_value) >= BACNET_MAX_INSTANCE ||
            json_integer_value(new_value) < 0 ||
            json_integer_value(new_value) >= BACNET_MAX_INSTANCE) {
            *kind = "change_device_ids_error";
            return error_payload("INVALID_DEVICE_INSTANCE",
                "Device instances must be within the BACnet Device Instance range");
        }
        uint32_t old_id = (uint32_t)json_integer_value(old_value);
        uint32_t new_id = (uint32_t)json_integer_value(new_value);
        if (w && old_id == w->device_instance) {
            *kind = "change_device_ids_error";
            return error_payload("LOCAL_DEVICE_ID_CHANGE_FORBIDDEN",
                "Device Manager cannot change the BACnet C Worker's own Device Instance");
        }
        if (w && new_id == w->device_instance) {
            *kind = "change_device_ids_error";
            return error_payload("TARGET_DEVICE_INSTANCE_IS_LOCAL",
                "Target Device Instance is already owned by the BACnet C Worker");
        }
        if (old_id == new_id) {
            *kind = "change_device_ids_error";
            return error_payload("UNCHANGED_DEVICE_INSTANCE",
                "Old and new Device Instance values must differ");
        }
        for (size_t j = 0; j < i; ++j) {
            if (target_ids[j] == new_id ||
                (uint32_t)json_integer_value(json_array_get(current, j)) == old_id) {
                *kind = "change_device_ids_error";
                return error_payload("DUPLICATE_DEVICE_INSTANCE",
                    "Change Device ID batch contains duplicate source or target instances");
            }
        }
        target_ids[i] = new_id;
        for (unsigned j = 0; j < discovery_count; ++j) {
            if (discovery_entries[j].device_instance == old_id &&
                !discovery_entries[j].address_conflict &&
                avic_bacnet_source_address_is_unicast(&discovery_entries[j].source)) {
                if (entries[i]) {
                    *kind = "change_device_ids_error";
                    return error_payload("AMBIGUOUS_SOURCE_DEVICE",
                        "Source Device Instance has multiple BACnet addresses");
                }
                entries[i] = &discovery_entries[j];
            }
            if (discovery_entries[j].device_instance == new_id) {
                *kind = "change_device_ids_error";
                return error_payload("TARGET_DEVICE_INSTANCE_IN_USE",
                    "Target Device Instance is already present in the discovered network");
            }
        }
        if (!entries[i]) {
            *kind = "change_device_ids_error";
            return error_payload("SOURCE_DEVICE_NOT_UNIQUE",
                "Every source Device Instance must be discovered with one unambiguous address");
        }
    }

    /* Niagara preflights every proposed ID with a global Who-Is and waits
     * five seconds before sending any WriteProperty. Do the complete preflight
     * first so a collision never leaves a partially renamed batch. */
    for (size_t i = 0; i < count; ++i) {
        if (!change_device_id_probe(w, target_ids[i], 5000u)) {
            *kind = "change_device_ids_error";
            return error_payload("TARGET_DEVICE_INSTANCE_ALREADY_IN_USE",
                "Global Who-Is found the target Device Instance or the collision probe could not complete");
        }
    }

    changed = json_array();
    if (!changed) {
        *kind = "change_device_ids_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Change Device ID result");
    }
    for (size_t i = 0; i < count; ++i) {
        unsigned error_class = 0u, error_code = 0u;
        unsigned abort_reason = 0u, reject_reason = 0u;
        if (!change_device_id_write(entries[i], target_ids[i], 5000u,
                &error_class, &error_code, &abort_reason, &reject_reason)) {
            *kind = "change_device_ids_result";
            const char *failure_code = error_class || error_code ? "BACNET_ERROR" :
                abort_reason ? "BACNET_ABORT" :
                reject_reason ? "BACNET_REJECT" : "CHANGE_DEVICE_ID_WRITE_FAILED";
            return json_pack("{s:o,s:b,s:b,s:I,s:b,s:s,s:i,s:i,s:i}",
                "changed", changed,
                "all_writes_acknowledged", 0,
                "all_readbacks_verified", 0,
                "failed_index", (json_int_t)i,
                "reconciliation_required", 1,
                "failure_code", failure_code,
                "error_class", (int)error_class,
                "error_code", (int)error_code,
                "abort_or_reject_reason",
                    (int)(abort_reason ? abort_reason : reject_reason));
        }
        json_t *identifier = read_object_property(
            entries[i], OBJECT_DEVICE, target_ids[i],
            PROP_OBJECT_IDENTIFIER, BACNET_ARRAY_ALL, 5000u);
        json_t *identifier_value = identifier
            ? json_object_get(identifier, "value") : NULL;
        json_t *identifier_type = json_is_object(identifier_value)
            ? json_object_get(identifier_value, "object_type") : NULL;
        json_t *identifier_instance = json_is_object(identifier_value)
            ? json_object_get(identifier_value, "instance") : NULL;
        int readback_matches = json_is_string(
                identifier ? json_object_get(identifier, "kind") : NULL) &&
            strcmp(json_string_value(json_object_get(identifier, "kind")),
                "object_identifier") == 0 &&
            json_is_integer(identifier_type) &&
            json_integer_value(identifier_type) == OBJECT_DEVICE &&
            json_is_integer(identifier_instance) &&
            (uint32_t)json_integer_value(identifier_instance) == target_ids[i];
        if (identifier) json_decref(identifier);
        if (!readback_matches) {
            *kind = "change_device_ids_result";
            return json_pack("{s:o,s:b,s:b,s:I,s:b,s:s}",
                "changed", changed,
                "all_writes_acknowledged", 0,
                "all_readbacks_verified", 0,
                "failed_index", (json_int_t)i,
                "reconciliation_required", 1,
                "failure_code", "DEVICE_INSTANCE_READBACK_MISMATCH");
        }
        uint32_t old_instance = entries[i]->device_instance;
        /* Readback has confirmed the remote identity. Record it before
         * mutating local caches so every later local failure returns the
         * complete confirmed prefix for Station reconciliation. */
        json_t *mapping = json_pack("{s:i,s:i}",
            "old_device_instance", (int)old_instance,
            "new_device_instance", (int)target_ids[i]);
        if (!mapping || json_array_append(changed, mapping) != 0) {
            if (mapping) json_decref(mapping);
            *kind = "change_device_ids_result";
            return json_pack("{s:o,s:b,s:b,s:b,s:s,s:I}",
                "changed", changed,
                "all_writes_acknowledged", 0,
                "all_readbacks_verified", 0,
                "reconciliation_required", 1,
                "failure_code", "CHANGE_RESULT_ALLOCATION_FAILED",
                "failed_index", (json_int_t)i);
        }
        json_decref(mapping);
        address_remove_device(old_instance);
        entries[i]->device_instance = target_ids[i];
        address_add(target_ids[i],
            entries[i]->max_apdu ? entries[i]->max_apdu : MAX_APDU,
            &entries[i]->source);
        address_set_device_TTL(target_ids[i], 0u, true);
        if (w && w->telemetry &&
            avic_bacnet_telemetry_remap_device_instance(
                w->telemetry, old_instance, target_ids[i]) < 0) {
            *kind = "change_device_ids_result";
            return json_pack("{s:o,s:b,s:b,s:I,s:b,s:s}",
                "changed", changed,
                "all_writes_acknowledged", 0,
                "all_readbacks_verified", 0,
                "failed_index", (json_int_t)i,
                "reconciliation_required", 1,
                "failure_code", "TELEMETRY_BINDING_REMAP_CONFLICT");
        }
    }

    *kind = "change_device_ids_result";
    return json_pack("{s:o,s:b,s:b}",
        "changed", changed,
        "all_writes_acknowledged", 1,
        "all_readbacks_verified", 1);
}

static json_t *do_time_synchronize(
    worker_t *worker, json_t *payload, const char **kind)
{
    json_t *mode_value = json_object_get(payload, "mode");
    json_t *scope_value = json_object_get(payload, "scope");
    const char *mode = json_is_string(mode_value)
        ? json_string_value(mode_value) : NULL;
    const char *scope = json_is_string(scope_value)
        ? json_string_value(scope_value) : NULL;

    if (!json_is_object(payload) || json_object_size(payload) != 2u ||
        !mode || !scope ||
        (strcmp(mode, "local") != 0 && strcmp(mode, "utc") != 0) ||
        (strcmp(scope, "local_network_ports") != 0 &&
         strcmp(scope, "global_broadcast") != 0)) {
        *kind = "time_synchronize_error";
        return error_payload("INVALID_TIME_SYNCHRONIZATION",
            "Expected exactly mode=local|utc and scope=local_network_ports|global_broadcast");
    }
    if (!send_device_time_synchronization(worker, mode, scope)) {
        *kind = "time_synchronize_error";
        return error_payload("TIME_SYNCHRONIZATION_SEND_FAILED",
            "BACnet Network Layer TimeSynchronization send failed or the system clock is unavailable");
    }
    *kind = "time_synchronized";
    return json_pack("{s:s,s:s}", "mode", mode, "scope", scope);
}

static int valid_cov_subscription_keys(json_t *payload)
{
    static const char *const allowed[] = {
        "request_id", "operation", "device_instance", "object_type",
        "object_instance", "process_identifier", "property_id",
        "array_index", "cov_increment", "confirmed", "lifetime_seconds", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed,
        sizeof(allowed) / sizeof(allowed[0]));
}

/*
 * COV client requests use the pinned BACnet Stack TSM. Rust request_id is a
 * Station correlation token only; BACnet invoke IDs are allocated by the
 * stack and are never supplied by the caller.
 *
 * The command starts one bounded TSM transaction and returns immediately.
 * The idle loop services BACnet/IP, TSM retries, DCC and inbound COV traffic;
 * Supervisor polls the result by Station request ID. Renewal is another
 * SubscribeCOV request with a refreshed lifetime.
 */
static json_t *do_cov_subscription(worker_t *w, json_t *payload,
                                   const char **kind)
{
    json_int_t request_id, device_value, object_type_value, object_value;
    json_int_t process_value, lifetime_value, timeout_value;
    json_int_t property_value = -1;
    json_int_t array_value = -1;
    double cov_increment_value = 0.0;
    json_t *cov_increment_json = json_object_get(payload, "cov_increment");
    const char *operation = strval(payload, "operation");
    json_t *confirmed_json = json_object_get(payload, "confirmed");
    const discovery_entry_t *entry = NULL;
    BACNET_ADDRESS target = {0};
    BACNET_SUBSCRIBE_COV_DATA subscription = {0};
    cov_client_transaction_t *transaction = NULL;
    uint8_t invoke_id = 0u;
    uint64_t start_ms = 0u;
    int is_unsubscribe = operation && strcmp(operation, "unsubscribe") == 0;

    if (!valid_cov_subscription_keys(payload) ||
        !intval(payload, "request_id", &request_id) ||
        request_id < 1 || request_id > UINT8_MAX ||
        !operation ||
        (strcmp(operation, "subscribe") != 0 &&
         strcmp(operation, "renew") != 0 &&
         strcmp(operation, "unsubscribe") != 0) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE - 1 ||
        !intval(payload, "object_type", &object_type_value) ||
        object_type_value < 0 || object_type_value >= 64 ||
        !intval(payload, "object_instance", &object_value) ||
        object_value < 0 || object_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "process_identifier", &process_value) ||
        process_value < 0 || (uint64_t)process_value > UINT32_MAX ||
        !json_is_boolean(confirmed_json) ||
        !intval(payload, "lifetime_seconds", &lifetime_value) ||
        lifetime_value < 0 || lifetime_value > 86400 ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value > w->timeout_ms ||
        (is_unsubscribe && lifetime_value != 0) ||
        (!is_unsubscribe && lifetime_value < 300)) {
        *kind = "cov_subscription_error";
        return error_payload("INVALID_COV_SUBSCRIPTION",
            "Invalid COV request, operation, identity, lifetime or correlation token");
    }

    if (cov_client_has_request((uint8_t)request_id)) {
        *kind = "cov_subscription_error";
        return error_payload("COV_REQUEST_ID_IN_USE",
            "Station request ID is still retained by an active or terminal COV transaction");
    }

    json_t *property_json = json_object_get(payload, "property_id");
    json_t *array_json = json_object_get(payload, "array_index");
    if (property_json &&
        (!json_is_integer(property_json) ||
         (property_value = json_integer_value(property_json)) < 0 ||
         (uint64_t)property_value > (uint64_t)INT_MAX)) {
        *kind = "cov_subscription_error";
        return error_payload("INVALID_COV_PROPERTY",
            "property_id must be an unsigned BACnet property identifier");
    }
    if (array_json &&
        (!json_is_integer(array_json) ||
         (array_value = json_integer_value(array_json)) < 0 ||
         (uint64_t)array_value > UINT32_MAX || !property_json)) {
        *kind = "cov_subscription_error";
        return error_payload("INVALID_COV_ARRAY_INDEX",
            "array_index requires property_id and an unsigned value");
    }
    /* COV Increment is SubscribeCOVProperty-only. Keep omission distinct
     * from REAL 0.0 so the remote object retains its configured default. */
    if (cov_increment_json &&
        (!property_json || is_unsubscribe ||
         !(json_is_real(cov_increment_json) || json_is_integer(cov_increment_json)) ||
         (cov_increment_value = json_number_value(cov_increment_json)) < 0.0 ||
         !isfinite(cov_increment_value) || cov_increment_value > FLT_MAX)) {
        *kind = "cov_subscription_error";
        return error_payload("INVALID_COV_INCREMENT",
            "cov_increment must be a finite non-negative BACnet REAL on a property subscription");
    }

    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "cov_subscription_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "COV requires one unambiguous discovered BACnet source");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "cov_subscription_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "COV requires a previously discovered, unambiguous BACnet device");
    }
    target = entry->source;
    if (target.mac_len > MAX_MAC_LEN || target.len > MAX_MAC_LEN) {
        *kind = "cov_subscription_error";
        return error_payload("INVALID_DEVICE_ADDRESS",
            "Discovered BACnet address exceeds the supported address size");
    }

    subscription.subscriberProcessIdentifier = (uint32_t)process_value;
    subscription.monitoredObjectIdentifier.type =
        (BACNET_OBJECT_TYPE)object_type_value;
    subscription.monitoredObjectIdentifier.instance = (uint32_t)object_value;
    subscription.cancellationRequest = is_unsubscribe;
    subscription.issueConfirmedNotifications =
        json_is_true(confirmed_json) ? true : false;
    subscription.lifetime = is_unsubscribe ? 0u : (uint32_t)lifetime_value;
    subscription.covSubscribeToProperty = property_json != NULL;
    if (property_json) {
        subscription.monitoredProperty.property_identifier =
            (BACNET_PROPERTY_ID)property_value;
        subscription.monitoredProperty.property_array_index =
            array_json ? (BACNET_ARRAY_INDEX)array_value : BACNET_ARRAY_ALL;
    }
    if (cov_increment_json) {
        subscription.covIncrementPresent = true;
        subscription.covIncrement = (float)cov_increment_value;
    }

    /*
     * Establish the monotonic deadline before sending the APDU. If the clock
     * is unavailable, do not create a remote subscription that cannot be
     * timed out or retained for a retryable status lookup.
     */
    if (!monotonic_milliseconds(&start_ms)) {
        *kind = "cov_subscription_error";
        return error_payload("COV_CLOCK_UNAVAILABLE",
            "Monotonic clock is unavailable; COV request was not sent");
    }

    transaction = cov_client_allocate();
    if (!transaction) {
        *kind = "cov_subscription_error";
        return error_payload("COV_CAPACITY",
            "All bounded COV client transaction slots are in use");
    }
    transaction->target = target;
    transaction->request_id = (uint8_t)request_id;
    transaction->device_instance = (uint32_t)device_value;
    transaction->timeout_ms = (uint32_t)timeout_value;
    transaction->process_identifier = (uint32_t)process_value;
    transaction->object_type = (uint32_t)object_type_value;
    transaction->object_instance = (uint32_t)object_value;
    transaction->property_subscription = property_json != NULL;
    transaction->property_identifier = property_json ? (uint32_t)property_value : 0u;
    transaction->array_index = array_json ? (uint32_t)array_value : BACNET_ARRAY_ALL;
    (void)snprintf(transaction->operation, sizeof(transaction->operation), "%s", operation);
    transaction->started_ms = start_ms;
    invoke_id = Send_COV_Subscribe_Address(
        &target,
        (uint16_t)(entry->max_apdu ? entry->max_apdu : MAX_APDU),
        &subscription);
    if (!invoke_id) {
        cov_client_release(transaction);
        *kind = "cov_subscription_error";
        return error_payload("COV_TSM_UNAVAILABLE",
            "BACnet Stack could not allocate or send a COV transaction");
    }
    transaction->invoke_id = invoke_id;

    *kind = "cov_subscription_pending";
    return json_pack("{s:i,s:i,s:s,s:i,s:s}",
        "request_id", (int)request_id,
        "bacnet_invoke_id", (int)invoke_id,
        "operation", operation,
        "device_instance", (int)device_value,
        "state", "pending");
}

static int valid_cov_subscription_status_keys(json_t *payload)
{
    static const char *const allowed[] = { "request_id" };
    return object_has_only_keys(payload, allowed, 1u);
}

static json_t *do_cov_subscription_status(json_t *payload, const char **kind)
{
    json_int_t request_id;
    json_t *result = NULL;
    cov_client_transaction_t *transaction = NULL;
    int state;

    if (!valid_cov_subscription_status_keys(payload) ||
        !intval(payload, "request_id", &request_id) ||
        request_id < 1 || request_id > UINT8_MAX ||
        (transaction = cov_client_find_request((uint8_t)request_id)) == NULL) {
        *kind = "cov_subscription_error";
        return error_payload("COV_REQUEST_NOT_FOUND",
            "No pending COV operation matches this Station request ID");
    }

    state = transaction->state;
    *kind = "cov_subscription_status_result";
    if (state == 0) {
        return json_pack("{s:i,s:i,s:s}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "pending");
    }
    if (state == 1) {
        result = json_pack("{s:i,s:i,s:s,s:s,s:i,s:i,s:i,s:i,s:b}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "acknowledged",
            "operation", transaction->operation,
            "device_instance", (int)transaction->device_instance,
            "object_type", (int)transaction->object_type,
            "object_instance", (int)transaction->object_instance,
            "process_identifier", (int)transaction->process_identifier,
            "property_subscription", transaction->property_subscription != 0);
        if (result && transaction->property_subscription) {
            json_object_set_new(result, "property_identifier",
                json_integer((json_int_t)transaction->property_identifier));
            if (transaction->array_index != BACNET_ARRAY_ALL) {
                json_object_set_new(result, "array_index",
                    json_integer((json_int_t)transaction->array_index));
            }
        }
    } else if (state == -2) {
        result = json_pack("{s:i,s:i,s:s,s:s,s:i,s:i}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "failed",
            "code", "BACNET_ERROR",
            "error_class", (int)transaction->error_class,
            "error_code", (int)transaction->error_code);
    } else if (state == -3) {
        result = json_pack("{s:i,s:i,s:s,s:s,s:i}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "failed",
            "code", "BACNET_ABORT",
            "abort_reason", (int)transaction->abort_reason);
    } else if (state == -4) {
        result = json_pack("{s:i,s:i,s:s,s:s,s:i}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "failed",
            "code", "BACNET_REJECT",
            "reject_reason", (int)transaction->reject_reason);
    } else if (state == -5) {
        result = json_pack("{s:i,s:i,s:s,s:s}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "failed",
            "code", "BACNET_TIMEOUT");
    } else if (state == -6) {
        result = json_pack("{s:i,s:i,s:s,s:s}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "failed",
            "code", "COV_ACTIVE_SUBSCRIPTION_CAPACITY");
    } else {
        result = json_pack("{s:i,s:i,s:s,s:s}",
            "request_id", (int)transaction->request_id,
            "bacnet_invoke_id", (int)transaction->invoke_id,
            "state", "failed",
            "code", "COV_TRANSACTION_FAILED");
    }

    /*
     * Do not consume terminal results on read. The IPC response can be lost
     * after this function returns; keeping the result until the bounded
     * retention deadline lets Supervisor retry the status lookup safely.
     * cov_client_tick() releases the record and its TSM invoke ID later.
     */
    return result;
}

static int process(worker_t *w,json_t *r) {
    const char *kind=strval(r,"kind"),*contract=strval(r,"contract");
    json_int_t version,seq;json_t *p=json_object_get(r,"payload");
    if(!kind||!contract||strcmp(contract,"avic.driver.ipc")||!intval(r,"version",&version)||version!=1||
       !intval(r,"sequence",&seq)||seq<=0||!json_is_object(p)||!uuid_ok(strval(r,"message_id")))return 0;
    if(!w->initialized){if(strcmp(kind,"initialize")||!same_scope(w,r))return 0;w->initialized=1;}
    else if(!scope_ok(w,r))return 0;
    if (w->stopping) return 0;
    if ((uint64_t)seq <= w->incoming_sequence) return 0;
    w->incoming_sequence = (uint64_t)seq;
    const char *out_kind="error";json_t *out=NULL;
    if(!strcmp(kind,"initialize")){
        json_t *handshake_version=json_object_get(p,"handshake_version");
        if(!handshake_version){out_kind="initialized";out=json_pack("{s:s,s:i,s:s}","protocol","avic.driver.ipc","version",1,"worker_version","0.1.0");}
        else if(!json_is_integer(handshake_version)||json_integer_value(handshake_version)!=1){out=error_payload("UNSUPPORTED_HANDSHAKE","Unsupported Supervisor READY handshake version");}
        else{
            const char *driver_id=strval(p,"driver_id");
            if(!driver_id||strcmp(driver_id,"bacnet-ip"))out=error_payload("DRIVER_ID_MISMATCH","BACnet C Worker requires driver_id bacnet-ip");
            else{w->supervisor_handshake=1;out_kind="ready";out=json_pack("{s:s,s:s,s:s,s:o}",
                "driver_id",driver_id,"package_version","0.1.0","ipc_contract_version","1.0",
                "capabilities",json_pack("[s,s,s,s,s,s,s,s,s]","point.read","point.write","point.poll_batch","history.read","schedule.discover","schedule.details.read","schedule.calendar.read","diagnostics.read","cov.client.subscription"));}
        }
    }
    else if(!strcmp(kind,"heartbeat")){
        json_t *heartbeat_version=json_object_get(p,"heartbeat_version");
        json_t *nonce=json_object_get(p,"nonce");
        const char *nonce_value=valid_heartbeat_nonce(nonce)?json_string_value(nonce):NULL;
        if(!w->supervisor_handshake||!json_is_integer(heartbeat_version)||
           json_integer_value(heartbeat_version)!=1||!nonce_value)
            out=error_payload("INVALID_HEARTBEAT","Heartbeat requires negotiated READY and a bounded nonce");
        else{out_kind="heartbeat_ack";out=json_pack("{s:i,s:s}","heartbeat_version",1,"nonce",nonce_value);}
    }
    else if(!strcmp(kind,"configure")){
        if(w->started||has_secret(p)){out=error_payload("INVALID_CONFIGURATION","Worker running or secret field supplied");}
        else {
            /* A failed reconfiguration must never leave a previous Station
             * topology startable. Invalidate only after confirming the Worker
             * is stopped; the complete success path sets configured again. */
            w->configured = 0;
            avic_bacnet_telemetry_publisher_destroy(w->telemetry);
            w->telemetry = NULL;
            const char *proto = strval(p, "protocol");
            const char *host = strval(p, "host");
            const char *ip_port_id = strval(p, "ip_port_id");
            json_int_t port = 0, local_port = 0, network_number = 0, dev = 0, to = 0;
            json_int_t configured_router_lifetime = 0;
            json_t *router_lifetime_value =
                json_object_get(p, "router_entry_lifetime_ms");
            uint64_t router_lifetime_ms = AVIC_BACNET_ROUTER_ENTRY_LIFETIME_MS;
            int router_lifetime_invalid = router_lifetime_value != NULL &&
                (!json_is_integer(router_lifetime_value) ||
                 (configured_router_lifetime =
                    json_integer_value(router_lifetime_value)) < 0);
            if (!router_lifetime_invalid && router_lifetime_value != NULL) {
                router_lifetime_ms = (uint64_t)configured_router_lifetime;
                /* Niagara BBacnetNetworkLayer clamps configured lifetimes
                 * below five minutes instead of disabling route aging. */
                if (router_lifetime_ms <
                    AVIC_BACNET_ROUTER_ENTRY_MIN_LIFETIME_MS)
                    router_lifetime_ms =
                        AVIC_BACNET_ROUTER_ENTRY_MIN_LIFETIME_MS;
            }
            int ip_port_id_invalid =
                json_object_get(p, "ip_port_id") != NULL && ip_port_id == NULL;
            int has_ip = json_object_get(p, "host") != NULL ||
                json_object_get(p, "port") != NULL ||
                json_object_get(p, "local_port") != NULL ||
                json_object_get(p, "network_number") != NULL ||
                json_object_get(p, "ip_port_id") != NULL;
            if (ip_port_id == NULL) ip_port_id = "ip/default";
            if (router_lifetime_invalid) {
                out = error_payload("BACNET_ROUTER_LIFETIME_INVALID",
                    "router_entry_lifetime_ms must be a non-negative integer");
            } else if (ip_port_id_invalid) {
                out = error_payload("BACNET_IP_PORT_ID_INVALID", "ip_port_id must be a string");
            } else if (!valid_bacnet_ip_config_keys(p) ||
                !proto || strcmp(proto, "bacnet-ip") != 0 ||
                !intval(p, "device_instance", &dev) ||
                dev < 0 || dev > BACNET_MAX_INSTANCE ||
                !intval(p, "timeout_ms", &to) || to < 100 || to > 30000 ||
                (has_ip && (!ip_port_id[0] ||
                    strlen(ip_port_id) > AVIC_BACNET_MAX_PORT_ID_BYTES ||
                    !host || strlen(host) >= sizeof(w->host) ||
                    !intval(p, "port", &port) || port < 1 || port > 65535 ||
                    !intval(p, "local_port", &local_port) ||
                    local_port < 1 || local_port > 65535 ||
                    !intval(p, "network_number", &network_number) ||
                    network_number < 1 ||
                    network_number > AVIC_BACNET_MAX_NETWORK_NUMBER)) ||
                (!has_ip && (!json_is_array(json_object_get(p, "ports")) ||
                    json_array_size(json_object_get(p, "ports")) == 0u))) {
                out = error_payload("INVALID_CONFIGURATION",
                    "Expected bacnet-ip worker identity, device_instance and timeout_ms; provide either a complete IP uplink or one or more Supervisor-owned MS/TP ports");
            } else {
                BACNET_ADDRESS endpoint = {0};
                if (has_ip && !parse_ipv4(host, (unsigned)port, &endpoint)) {
                    out = error_payload("INVALID_CONFIGURATION",
                        "BACnet/IP host must be a valid IPv4 address");
                } else {
                    avic_bacnet_telemetry_publisher_destroy(w->telemetry);
                    w->telemetry = NULL;
                    int telemetry_configured =
                        avic_bacnet_telemetry_publisher_configure(
                            &w->telemetry, p, w->worker_id, w->generation);
                    if (telemetry_configured < 0) {
                        out = error_payload("INVALID_DATA_PLANE_CONFIGURATION",
                            "Data Plane descriptor and point_bindings must be complete, unique and valid");
                    } else {
                        free(w->mstp_ports);
                        w->mstp_ports = NULL;
                        w->mstp_port_count = 0u;
                        avic_bacnet_network_ports_init(&w->network_ports);
                        avic_bacnet_ports_status port_status = AVIC_BACNET_PORTS_OK;
                        if (has_ip) {
                            port_status = avic_bacnet_network_ports_add(
                                &w->network_ports, ip_port_id,
                                (uint16_t)network_number, AVIC_BACNET_PORT_IP,
                                (intptr_t)-1, 1u);
                        }
                        if (port_status != AVIC_BACNET_PORTS_OK) {
                            avic_bacnet_telemetry_publisher_destroy(w->telemetry);
                            w->telemetry = NULL;
                            out = error_payload("BACNET_NETWORK_PORT_INVALID",
                                avic_bacnet_ports_status_string(port_status));
                        } else if (!configure_mstp_ports(w, p)) {
                            free(w->mstp_ports);
                            w->mstp_ports = NULL;
                            w->mstp_port_count = 0u;
                            avic_bacnet_telemetry_publisher_destroy(w->telemetry);
                            w->telemetry = NULL;
                            out = error_payload("BACNET_MSTP_PORT_CONFIGURATION_INVALID",
                                "Each MS/TP port requires a unique port_id/network_number and a Supervisor-inherited serial handle");
                        } else if (!has_ip && w->mstp_port_count == 0u) {
                            avic_bacnet_telemetry_publisher_destroy(w->telemetry);
                            w->telemetry = NULL;
                            out = error_payload("BACNET_NETWORK_PORT_INVALID",
                                "At least one enabled BACnet Network Layer port is required");
                        } else {
                            if (has_ip) {
                                strcpy(w->host, host);
                                w->port = (unsigned)port;
                                w->local_port = (unsigned)local_port;
                                w->network_number = (unsigned)network_number;
                            } else {
                                w->host[0] = '\0';
                                w->port = 0u;
                                w->local_port = 0u;
                                w->network_number =
                                    w->mstp_ports[0].network_number;
                            }
                            w->device_instance = (unsigned)dev;
                            w->timeout_ms = (unsigned)to;
                            w->router_entry_lifetime_ms = router_lifetime_ms;
                            w->configured = 1;
                            out_kind = "configured";
                            out = json_pack("{s:b,s:s,s:b,s:s,s:b,s:I,s:I}",
                                "configured", 1,
                                "protocol", "bacnet-ip",
                                "ip_enabled", has_ip,
                                "network_mode", has_ip
                                    ? (w->mstp_port_count != 0u ? "mixed" : "ip-only")
                                    : "mstp-only",
                                "telemetry_enabled", telemetry_configured == 1,
                                "registered_port_count",
                                    (json_int_t)w->network_ports.count,
                                "router_entry_lifetime_ms",
                                    (json_int_t)w->router_entry_lifetime_ms);
                        }
                    }
                }
            }
        }
} else if(!strcmp(kind,"start")){
        if(!w->configured)out=error_payload("CONFIGURE_REQUIRED","Configure worker first");
        else if(!start_stack(w))out=error_payload("DATALINK_INIT_FAILED",
            "BACnet Network could not start every configured IP/MS-TP port");
        else{w->started=1;out_kind="status";out=json_pack("{s:s,s:b}","state","RUNNING","write_supported",1);}
    } else if(!strcmp(kind,"who_has")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_who_has(w,p,&out_kind);
    } else if(!strcmp(kind,"time_synchronize")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_time_synchronize(w,p,&out_kind);
    } else if(!strcmp(kind,"change_device_ids")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_change_device_ids(w,p,&out_kind);
    } else if(!strcmp(kind,"discover")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover(w,p,&out_kind);
    } else if(!strcmp(kind,"read")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read(w,p,&out_kind);
    } else if(!strcmp(kind,"write_point")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_write_point(w,p,&out_kind);
    } else if(!strcmp(kind,"discover_schedules")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover_schedules(w,p,&out_kind);
    } else if(!strcmp(kind,"read_schedule_details")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read_schedule_details(w,p,&out_kind);
    } else if(!strcmp(kind,"read_calendar_details")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read_calendar_details(w,p,&out_kind);
    } else if(!strcmp(kind,"cov_subscription")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_cov_subscription(w,p,&out_kind);
    } else if(!strcmp(kind,"cov_subscription_status")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_cov_subscription_status(p,&out_kind);
    } else if(!strcmp(kind,"poll_batch")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_poll_batch(w,p,&out_kind);
    } else if(!strcmp(kind,"enumerate_point_objects")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_enumerate_point_objects(w,p,&out_kind);
    } else if(!strcmp(kind,"discover_point_properties")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover_point_properties(w,p,&out_kind);
    } else if(!strcmp(kind,"read_history")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read_history(w,p,&out_kind);
    } else if(!strcmp(kind,"discover_point_array_elements")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover_point_array_elements(w,p,&out_kind);
    } else if(!strcmp(kind,"discover_point_facets")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover_point_facets(w,p,&out_kind);
    } else if(!strcmp(kind,"check_point_priority_array")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(bacnet_initiation_blocked())out=error_payload("COMMUNICATION_DISABLED","BACnet DeviceCommunicationControl blocks initiated requests");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_check_point_priority_array(w,p,&out_kind);
    } else if(!strcmp(kind,"stop")){
        json_t *stop_version=json_object_get(p,"stop_version");
        const char *attempt_id=strval(p,"lifecycle_attempt_id");
        if(json_object_size(p)!=2||!json_is_integer(stop_version)||
           json_integer_value(stop_version)!=1||!uuid_ok(attempt_id)){
            out=error_payload("INVALID_STOP","STOP v1 requires exactly stop_version=1 and a UUID lifecycle_attempt_id");
        }else{
            if(w->started)stop_stack(w);
            w->started=0;
            w->stopping=1;
            out_kind="stop_ack";
            out=json_pack("{s:i,s:s}","stop_version",1,"lifecycle_attempt_id",attempt_id);
        }
    }
    else if(!strcmp(kind,"get_status")){out_kind="status";out=json_pack("{s:s,s:b,s:b}","state",w->started?"RUNNING":"STOPPED","configured",w->configured,"write_supported",1);}
    else if(!strcmp(kind,"shutdown"))out=error_payload("STOP_ACK_REQUIRED","Legacy uncorrelated shutdown is forbidden; use STOP v1");
    else if(!strcmp(kind,"write"))out=error_payload("UNSUPPORTED_COMMAND","Use the fenced write_point command");
    else out=error_payload("UNKNOWN_COMMAND","Unsupported IPC command");
    if (!out) {
        fprintf(stderr, "BACnet C Worker: command %s produced no response payload\\n", kind);
        return 0;
    }
    json_t *reply = response(w, r, out_kind, out);
    if (!reply) {
        fprintf(stderr, "BACnet C Worker: command %s could not construct correlated response\\n", kind);
        return 0;
    }
    int ok = write_frame(reply);
    json_decref(reply);
    if (!ok) {
        fprintf(stderr, "BACnet C Worker: command %s could not write correlated response\\n", kind);
    }
    return ok;
}
/*
 * The Supervisor IPC stream is the command plane; BACnet/IP is an independent
 * continuously serviced data plane. Do not block forever in read_frame(): an
 * idle Worker must still receive confirmed server requests (including COV
 * subscriptions) and run the BACnet TSM/maintenance timers.
 */
static int supervisor_input_ready(int timeout_ms)
{
#ifdef _WIN32
    (void)timeout_ms;
    DWORD available = 0;
    if (PeekNamedPipe(GetStdHandle(STD_INPUT_HANDLE), NULL, 0, NULL,
            &available, NULL)) {
        if (available > 0u) return 1;
        if (timeout_ms > 0) Sleep((DWORD)timeout_ms);
        return 0;
    }
    return GetLastError() == ERROR_BROKEN_PIPE ? 1 : -1;
#else
    struct pollfd descriptor = { STDIN_FILENO, POLLIN, 0 };
    int result;
    do {
        result = poll(&descriptor, 1, timeout_ms);
    } while (result < 0 && errno == EINTR);
    if (result < 0) return -1;
    if (result == 0) return 0;
    if (descriptor.revents & (POLLIN | POLLHUP)) return 1;
    if (descriptor.revents & (POLLERR | POLLNVAL)) return -1;
    return 0;
#endif
}

static int bacnet_idle_receive_tick(worker_t *w, uint64_t *previous_ms,
                                    uint64_t *maintenance_ms)
{
    uint64_t now_ms = 0;
    if (!w || !previous_ms || !maintenance_ms) return 0;
    if (!monotonic_milliseconds(&now_ms) || now_ms < *previous_ms) return 0;
    uint64_t delta_ms = now_ms - *previous_ms;
    if (w->started) {
        BACNET_ADDRESS source = {0};
        uint8_t rx[MAX_MPDU] = {0};
        uint16_t received = 0u;
        if (w->ip_datalink_started) {
            received = avic_bacnet_network_link_receive(
                &w->ip_network_link, &source, rx, MAX_MPDU);
            if (received > 0u) {
                dispatch_bacnet_network_npdu_on_port(
                    w, (uint16_t)w->network_number, &source, rx, received);
            }
        }
        for (size_t i = 0u; i < w->mstp_port_count; ++i) {
            mstp_runtime_port_t *port = &w->mstp_ports[i];
            if (!port->started) continue;
            memset(&source, 0, sizeof(source));
            received = avic_bacnet_network_link_receive(
                &port->link, &source, rx, MAX_MPDU);
            if (received > 0u) {
                dispatch_bacnet_network_npdu_on_port(
                    w, port->network_number, &source, rx, received);
            }
            worker_disable_faulted_mstp_port(w, port);
        }
        tsm_timer_milliseconds((uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
        cov_client_tick(now_ms);
        avic_bacnet_cov_transport_tick();
        if (w->telemetry && !avic_bacnet_cov_worker_pump(
                w->telemetry, w->device_instance, now_ms)) return 0;
    }
    *maintenance_ms += delta_ms;
    while (*maintenance_ms >= 1000u) {
        if (w->started) {
            /* Niagara's router-table and pending-route maintenance is
             * periodic, not traffic-driven. Keep it on the Worker maintenance
             * clock so idle networks still expire routes and retry discovery. */
            avic_bacnet_network_layer_set_time(&w->network_layer, now_ms);
            (void)avic_bacnet_network_layer_purge_expired(
                &w->network_layer, now_ms,
                w->router_entry_lifetime_ms != 0u ?
                    w->router_entry_lifetime_ms :
                    AVIC_BACNET_ROUTER_ENTRY_LIFETIME_MS);
            worker_datalink_maintenance_timer();
        }
        /* DCC duration is a Station-issued mirror and continues while the
         * Worker is stopped, so a finite disable cannot become permanent. */
        dcc_timer_seconds(1u);
        *maintenance_ms -= 1000u;
    }
    *previous_ms = now_ms;
    return 1;
}

int main(int argc,char **argv) {
    (void)argv;if(argc!=1)return 64;
#ifdef _WIN32
    if(_setmode(_fileno(stdin),_O_BINARY)==-1||_setmode(_fileno(stdout),_O_BINARY)==-1)return 4;
#endif
    worker_t w;memset(&w,0,sizeof(w));
    uint64_t previous_ms = 0, maintenance_ms = 0;
    if (!monotonic_milliseconds(&previous_ms)) return 5;
    for (;;) {
        int ready = supervisor_input_ready(1);
        if (ready < 0) {
            worker_release(&w);
            return 2;
        }
        if (ready > 0) {
            json_t *r = NULL;
            int rc = read_frame(&r);
            if (rc == 0) break;
            if (rc < 0) {
                worker_release(&w);
                return 2;
            }
            int ok = process(&w, r);
            json_decref(r);
            if (!ok) {
                worker_release(&w);
                return 3;
            }
            /* A synchronous command may have spent time in its own receive
             * loop. Rebase the idle timer before returning to multiplexing. */
            if (!monotonic_milliseconds(&previous_ms)) {
                worker_release(&w);
                return 5;
            }
            maintenance_ms = 0;
        }
        if (!bacnet_idle_receive_tick(&w, &previous_ms, &maintenance_ms)) {
            worker_release(&w);
            return 5;
        }
    }
    worker_release(&w);
    return 0;
}
