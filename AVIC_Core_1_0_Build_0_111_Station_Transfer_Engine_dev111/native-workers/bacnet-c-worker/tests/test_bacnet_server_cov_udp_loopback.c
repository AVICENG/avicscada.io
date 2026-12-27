#define _POSIX_C_SOURCE 200809L
#include "bacnet_server_cov_transport.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <arpa/inet.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "bacnet/bacdef.h"
#include "bacnet/apdu.h"
#include "bacnet/abort.h"
#include "bacnet/bacerror.h"
#include "bacnet/reject.h"
#include "bacnet/basic/npdu/h_npdu.h"
#include "bacnet/basic/service/h_apdu.h"
#include "bacnet/basic/tsm/tsm.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/datalink/bip.h"
#include "bacnet/npdu.h"
#include "bacnet/datalink/dlenv.h"
#include "bacnet_network_layer.h"

#define TEST_TIMEOUT_MS 1500
#define BVLC_HEADER_SIZE 4u
#define NPDU_HEADER_SIZE 2u
#define APDU_OFFSET (BVLC_HEADER_SIZE + NPDU_HEADER_SIZE)

static int receiver_socket = -1;
static struct sockaddr_in worker_address;
static avic_bacnet_network_layer cov_network_layer;

static int cov_test_network_send(
    void *context, const BACNET_ADDRESS *destination,
    const uint8_t *npdu, uint16_t npdu_length)
{
    (void)context;
    (void)destination;
    return npdu != NULL ? (int)npdu_length : 0;
}

static int cov_test_network_deliver(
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

static uint16_t reserve_udp_port(void)
{
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    assert(fd >= 0);
    struct sockaddr_in address;
    memset(&address, 0, sizeof(address));
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    address.sin_port = 0;
    assert(bind(fd, (struct sockaddr *)&address, sizeof(address)) == 0);
    socklen_t length = sizeof(address);
    assert(getsockname(fd, (struct sockaddr *)&address, &length) == 0);
    uint16_t port = ntohs(address.sin_port);
    close(fd);
    return port;
}

static void simple_ack_handler(BACNET_ADDRESS *source, uint8_t invoke_id)
{
    avic_bacnet_cov_transport_simple_ack(source, invoke_id);
}

static void error_handler(BACNET_ADDRESS *source, uint8_t invoke_id,
    BACNET_ERROR_CLASS error_class, BACNET_ERROR_CODE error_code)
{
    (void)error_class;
    avic_bacnet_cov_transport_failure(source, invoke_id, (uint8_t)error_code);
}

static void reject_handler(BACNET_ADDRESS *source, uint8_t invoke_id,
    uint8_t reason)
{
    avic_bacnet_cov_transport_failure(source, invoke_id, reason);
}

static void abort_handler(BACNET_ADDRESS *source, uint8_t invoke_id,
    uint8_t reason, bool server)
{
    (void)server;
    avic_bacnet_cov_transport_failure(source, invoke_id, reason);
}

static void initialize_stack(void)
{
    uint16_t worker_port = reserve_udp_port();
    receiver_socket = socket(AF_INET, SOCK_DGRAM, 0);
    assert(receiver_socket >= 0);

    struct sockaddr_in receiver;
    memset(&receiver, 0, sizeof(receiver));
    receiver.sin_family = AF_INET;
    receiver.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    receiver.sin_port = 0;
    assert(bind(receiver_socket, (struct sockaddr *)&receiver, sizeof(receiver)) == 0);
    socklen_t receiver_length = sizeof(receiver);
    assert(getsockname(receiver_socket, (struct sockaddr *)&receiver,
        &receiver_length) == 0);

    char port_text[16];
    assert(snprintf(port_text, sizeof(port_text), "%u", (unsigned)worker_port) > 0);
    assert(setenv("BACNET_IFACE", "lo", 1) == 0);
    assert(setenv("BACNET_IP_PORT", port_text, 1) == 0);
    assert(setenv("BACNET_IP_BROADCAST_PORT", port_text, 1) == 0);
    dlenv_init();
    /* The loopback peer uses an unqualified IPv4 Station address. Bind that
     * test address to the same explicit BACnet/IP network as production. */
    assert(avic_bacnet_cov_transport_set_default_ip_network(3001u));
    /* Mirror production: the shared Network Layer resolves the ingress
     * physical port and qualifies the source before APDU correlation. */
    avic_bacnet_network_layer_init(
        &cov_network_layer, cov_test_network_deliver, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &cov_network_layer, 3001u, cov_test_network_send, NULL)
        == AVIC_BACNET_NETWORK_OK);

    /* The BACnet/IP socket must be bound to loopback as well as the
     * independent recipient; the Linux stack otherwise defaults to eth0. */
    BACNET_ADDRESS local_address;
    memset(&local_address, 0, sizeof(local_address));
    datalink_get_my_address(&local_address);
    assert(local_address.mac_len == 6u);
    assert(local_address.mac[0] == 127u && local_address.mac[1] == 0u &&
        local_address.mac[2] == 0u && local_address.mac[3] == 1u);

    memset(&worker_address, 0, sizeof(worker_address));
    worker_address.sin_family = AF_INET;
    worker_address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    worker_address.sin_port = htons(worker_port);

    apdu_set_confirmed_simple_ack_handler(
        SERVICE_CONFIRMED_COV_NOTIFICATION, simple_ack_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_COV_NOTIFICATION, error_handler);
    apdu_set_reject_handler(reject_handler);
    apdu_set_abort_handler(abort_handler);
}

static BACNET_ADDRESS make_destination(uint16_t port)
{
    BACNET_ADDRESS destination;
    memset(&destination, 0, sizeof(destination));
    destination.mac[0] = 127u;
    destination.mac[1] = 0u;
    destination.mac[2] = 0u;
    destination.mac[3] = 1u;
    destination.mac[4] = (uint8_t)(port >> 8);
    destination.mac[5] = (uint8_t)port;
    destination.mac_len = 6u;
    return destination;
}

static BACNET_COV_DATA make_notification(BACNET_PROPERTY_VALUE *value)
{
    BACNET_COV_DATA notification;
    memset(&notification, 0, sizeof(notification));
    memset(value, 0, sizeof(*value));
    notification.subscriberProcessIdentifier = 0x10203040u;
    notification.initiatingDeviceIdentifier = 1234u;
    notification.monitoredObjectIdentifier.type = OBJECT_ANALOG_INPUT;
    notification.monitoredObjectIdentifier.instance = 17u;
    notification.timeRemaining = 60u;
    value->propertyIdentifier = PROP_PRESENT_VALUE;
    value->propertyArrayIndex = BACNET_ARRAY_ALL;
    value->value.tag = BACNET_APPLICATION_TAG_REAL;
    value->value.type.Real = 21.75f;
    notification.listOfValues = value;
    return notification;
}

static size_t receive_notification(uint8_t *packet, size_t capacity)
{
    struct pollfd descriptor = { receiver_socket, POLLIN, 0 };
    assert(poll(&descriptor, 1, TEST_TIMEOUT_MS) == 1);
    ssize_t received = recv(receiver_socket, packet, capacity, 0);
    assert(received > (ssize_t)APDU_OFFSET);
    assert(packet[0] == 0x81u);
    assert(packet[1] == 0x0au);
    assert((((unsigned)packet[2] << 8) | packet[3]) == (unsigned)received);
    if (packet[4] != 0x01u) {
        fprintf(stderr, "unexpected BACnet NPDU header: len=%zd bytes=%02x %02x %02x %02x %02x %02x\\n",
            received, packet[0], packet[1], packet[2], packet[3], packet[4], packet[5]);
    }
    assert(packet[4] == 0x01u);
    return (size_t)received;
}

static uint8_t send_notification(int confirmed, uint64_t delivery_id)
{
    BACNET_PROPERTY_VALUE value;
    BACNET_COV_DATA notification = make_notification(&value);
    BACNET_ADDRESS destination;
    uint8_t packet[2048];
    avic_bacnet_cov_transport_event_t event;

    socklen_t receiver_length = sizeof(struct sockaddr_in);
    struct sockaddr_in receiver;
    assert(getsockname(receiver_socket, (struct sockaddr *)&receiver,
        &receiver_length) == 0);
    destination = make_destination(ntohs(receiver.sin_port));

    avic_bacnet_cov_transport_reset();
    /* reset() clears transport configuration as well as pending deliveries;
     * restore the production IP-network binding for every loopback exchange. */
    assert(avic_bacnet_cov_transport_set_default_ip_network(3001u));
    assert(avic_bacnet_cov_transport_send(&destination, MESSAGE_PRIORITY_NORMAL,
        confirmed, delivery_id, &notification) == 1);
    size_t packet_length = receive_notification(packet, sizeof(packet));
    assert(packet[APDU_OFFSET] == (confirmed
        ? PDU_TYPE_CONFIRMED_SERVICE_REQUEST
        : PDU_TYPE_UNCONFIRMED_SERVICE_REQUEST));
    if (confirmed) {
        assert(packet[APDU_OFFSET + 3u] == SERVICE_CONFIRMED_COV_NOTIFICATION);
        return packet[APDU_OFFSET + 2u];
    }
    assert(packet[APDU_OFFSET + 1u] == SERVICE_UNCONFIRMED_COV_NOTIFICATION);
    assert(avic_bacnet_cov_transport_take_event(&event) == 1);
    assert(event.delivery_id == delivery_id);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(packet_length > APDU_OFFSET + 2u);
    return 0u;
}

static void send_response_apdu(const uint8_t *apdu, size_t apdu_length)
{
    uint8_t frame[64];
    size_t frame_length = APDU_OFFSET + apdu_length;
    assert(frame_length <= sizeof(frame));
    frame[0] = 0x81u;
    frame[1] = 0x0au;
    frame[2] = (uint8_t)(frame_length >> 8);
    frame[3] = (uint8_t)frame_length;
    frame[4] = 0x01u;
    frame[5] = 0x00u;
    memcpy(frame + APDU_OFFSET, apdu, apdu_length);
    assert(sendto(receiver_socket, frame, frame_length, 0,
        (struct sockaddr *)&worker_address, sizeof(worker_address))
        == (ssize_t)frame_length);
}

static void receive_and_dispatch_response(void)
{
    BACNET_ADDRESS source;
    uint8_t packet[2048];
    uint16_t received = datalink_receive(&source, packet, sizeof(packet), 1000u);
    assert(received > 0u);
    /* Direct npdu_handler() dispatch bypasses ingress-port resolution and
     * leaves source.net=0, so a valid UDP ACK cannot settle its COV lease. */
    assert(avic_bacnet_network_layer_receive(
        &cov_network_layer, 3001u, &source, packet, received)
        == AVIC_BACNET_NETWORK_OK);
}

static void assert_failure_event(uint64_t delivery_id, uint8_t invoke_id,
    uint8_t reason)
{
    avic_bacnet_cov_transport_event_t event;
    assert(avic_bacnet_cov_transport_take_event(&event) == 1);
    assert(event.delivery_id == delivery_id);
    assert(event.invoke_id == invoke_id);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_FAILED);
    assert(event.reason == reason);
    assert(avic_bacnet_cov_transport_take_event(&event) == 0);
}


static uint8_t captured_apdu[2048];
static unsigned captured_apdu_length;
static int captured_send_count;

static int capture_network_layer_send(
    BACNET_ADDRESS *destination, BACNET_NPDU_DATA *npdu_data,
    uint8_t *apdu, unsigned apdu_length)
{
    assert(destination != NULL);
    assert(npdu_data != NULL);
    assert(apdu != NULL);
    assert(apdu_length > 0u);
    assert(apdu_length <= sizeof(captured_apdu));
    memcpy(captured_apdu, apdu, apdu_length);
    captured_apdu_length = apdu_length;
    ++captured_send_count;
    return (int)apdu_length;
}

static void test_network_layer_callback_receives_apdu_only(void)
{
    BACNET_PROPERTY_VALUE value;
    BACNET_COV_DATA notification = make_notification(&value);
    BACNET_ADDRESS destination = make_destination(47808u);
    avic_bacnet_cov_transport_event_t event;

    /* The callback exercises the resolved BACnet/IP address identity. */
    destination.net = 3001u;

    memset(captured_apdu, 0, sizeof(captured_apdu));
    captured_apdu_length = 0u;
    captured_send_count = 0;
    avic_bacnet_cov_transport_reset();
    datalink_set_send_callback(capture_network_layer_send);

    assert(avic_bacnet_cov_transport_send(&destination,
        MESSAGE_PRIORITY_NORMAL, 1, 7007u, &notification) == 1);
    assert(captured_send_count == 1);
    assert(captured_apdu_length >= 4u);
    assert(captured_apdu[0] == PDU_TYPE_CONFIRMED_SERVICE_REQUEST);
    assert(captured_apdu[2] != 0u);
    assert(captured_apdu[3] == SERVICE_CONFIRMED_COV_NOTIFICATION);

    avic_bacnet_cov_transport_simple_ack(&destination, captured_apdu[2]);
    assert(avic_bacnet_cov_transport_take_event(&event) == 1);
    assert(event.delivery_id == 7007u);
    assert(event.invoke_id == captured_apdu[2]);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(avic_bacnet_cov_transport_take_event(&event) == 0);

    datalink_set_send_callback(NULL);
    avic_bacnet_cov_transport_reset();
}

static int send_udp_npdu(
    BACNET_ADDRESS *destination, BACNET_NPDU_DATA *npdu_data,
    uint8_t *apdu, unsigned apdu_length)
{
    uint8_t packet[4096];
    int header_length;
    if (destination == NULL || npdu_data == NULL || apdu == NULL)
        return -1;
    header_length = npdu_encode_pdu(packet, destination, NULL, npdu_data);
    if (header_length <= 0 || (size_t)header_length > sizeof(packet) ||
        apdu_length > sizeof(packet) - (size_t)header_length)
        return -1;
    memcpy(packet + header_length, apdu, apdu_length);
    /* datalink_send_pdu is below the NPDU encoder. The Worker callback
     * normally performs this encoding through the shared BACnet Network
     * Layer; this loopback adapter mirrors that path before BIP UDP send. */
    return bip_send_pdu(destination, npdu_data, packet,
        (unsigned)header_length + apdu_length);
}

static void test_unconfirmed_udp_delivery(void)
{
    avic_bacnet_cov_transport_event_t event;
    (void)send_notification(0, 7001u);
    assert(avic_bacnet_cov_transport_take_event(&event) == 0);
}

static void test_confirmed_simple_ack_udp_round_trip(void)
{
    uint8_t apdu[3];
    uint8_t invoke_id = send_notification(1, 7002u);
    apdu[0] = PDU_TYPE_SIMPLE_ACK;
    apdu[1] = invoke_id;
    apdu[2] = SERVICE_CONFIRMED_COV_NOTIFICATION;
    send_response_apdu(apdu, sizeof(apdu));
    receive_and_dispatch_response();
    avic_bacnet_cov_transport_event_t event;
    assert(avic_bacnet_cov_transport_take_event(&event) == 1);
    assert(event.delivery_id == 7002u);
    assert(event.invoke_id == invoke_id);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
}

static void test_confirmed_timeout_uses_real_tsm_timer(void)
{
    uint16_t previous_timeout = apdu_timeout();
    uint8_t previous_retries = apdu_retries();
    apdu_timeout_set(1u);
    apdu_retries_set(0u);

    uint8_t invoke_id = send_notification(1, 7006u);
    tsm_timer_milliseconds(1u);
    avic_bacnet_cov_transport_tick();
    assert_failure_event(7006u, invoke_id, 0xffu);

    apdu_timeout_set(previous_timeout);
    apdu_retries_set(previous_retries);
}

static void test_confirmed_error_reject_abort_udp_round_trips(void)
{
    uint8_t apdu[16];
    uint8_t invoke_id;
    int length;

    invoke_id = send_notification(1, 7003u);
    length = bacerror_encode_apdu(apdu, invoke_id,
        SERVICE_CONFIRMED_COV_NOTIFICATION, ERROR_CLASS_SERVICES, ERROR_CODE_OTHER);
    assert(length > 0);
    send_response_apdu(apdu, (size_t)length);
    receive_and_dispatch_response();
    assert_failure_event(7003u, invoke_id, (uint8_t)ERROR_CODE_OTHER);

    invoke_id = send_notification(1, 7004u);
    length = reject_encode_apdu(apdu, invoke_id, REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);
    assert(length > 0);
    send_response_apdu(apdu, (size_t)length);
    receive_and_dispatch_response();
    assert_failure_event(7004u, invoke_id, REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);

    invoke_id = send_notification(1, 7005u);
    length = abort_encode_apdu(apdu, invoke_id, ABORT_REASON_OTHER, true);
    assert(length > 0);
    send_response_apdu(apdu, (size_t)length);
    receive_and_dispatch_response();
    assert_failure_event(7005u, invoke_id, ABORT_REASON_OTHER);
}

int main(void)
{
    initialize_stack();
    test_network_layer_callback_receives_apdu_only();
    /* Restore the production Network Layer boundary for UDP loopback. */
    datalink_set_send_callback(send_udp_npdu);
    test_unconfirmed_udp_delivery();
    test_confirmed_simple_ack_udp_round_trip();
    test_confirmed_error_reject_abort_udp_round_trips();
    test_confirmed_timeout_uses_real_tsm_timer();
    datalink_set_send_callback(NULL);
    avic_bacnet_cov_transport_reset();
    datalink_cleanup();
    close(receiver_socket);
    puts("BACnet COV UDP loopback integration: PASS");
    return 0;
}
