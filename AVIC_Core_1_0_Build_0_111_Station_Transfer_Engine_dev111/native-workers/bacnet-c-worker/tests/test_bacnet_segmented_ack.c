#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacdef.h"
#include "bacnet/npdu.h"

int avic_bacnet_segmented_ack_append_for_test(
    BACNET_ADDRESS *source, uint8_t invoke_id, uint8_t sequence,
    uint8_t proposed_window, uint8_t service_choice,
    const uint8_t *segment_data, uint16_t segment_length, bool more_follows,
    uint8_t **complete_data, uint16_t *complete_length,
    uint8_t *complete_service_choice);
void avic_bacnet_segmented_ack_clear_for_test(void);
void avic_bacnet_segmented_ack_set_test_transport(
    void (*get_address)(BACNET_ADDRESS *),
    int (*send_pdu)(BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned));

static unsigned SegmentAck_Count;
static uint8_t Last_SegmentAck[4];

static void test_get_my_address(BACNET_ADDRESS *address)
{
    memset(address, 0, sizeof(*address));
    address->net = 0;
    address->len = 0;
    address->mac_len = 6;
    address->mac[0] = 192;
    address->mac[1] = 0;
    address->mac[2] = 2;
    address->mac[3] = 1;
    address->mac[4] = 0xba;
    address->mac[5] = 0xc0;
}

static int test_send_pdu(
    BACNET_ADDRESS *destination, BACNET_NPDU_DATA *npdu_data,
    uint8_t *pdu, unsigned pdu_len)
{
    (void)destination;
    (void)npdu_data;
    if (pdu_len >= sizeof(Last_SegmentAck)) {
        memcpy(Last_SegmentAck, &pdu[pdu_len - sizeof(Last_SegmentAck)],
            sizeof(Last_SegmentAck));
        SegmentAck_Count++;
    }
    return (int)pdu_len;
}

#define CHECK(condition)                                                        \
    do {                                                                        \
        if (!(condition)) {                                                     \
            fprintf(stderr, "segmented ACK test failed at line %d: %s\\n",   \
                __LINE__, #condition);                                          \
            return 1;                                                           \
        }                                                                       \
    } while (0)

static BACNET_ADDRESS test_source(uint8_t last_octet)
{
    BACNET_ADDRESS address;
    memset(&address, 0, sizeof(address));
    address.net = 0;
    address.len = 0;
    address.mac_len = 6;
    address.mac[0] = 192;
    address.mac[1] = 0;
    address.mac[2] = 2;
    address.mac[3] = 10;
    address.mac[4] = 0xba;
    address.mac[5] = last_octet;
    return address;
}

static int append_segment(
    BACNET_ADDRESS *source, uint8_t invoke_id, uint8_t sequence,
    uint8_t window, uint8_t service, const uint8_t *data, uint16_t length,
    bool more, uint8_t **complete, uint16_t *complete_length,
    uint8_t *complete_service)
{
    return avic_bacnet_segmented_ack_append_for_test(
        source, invoke_id, sequence, window, service, data, length, more,
        complete, complete_length, complete_service);
}

static void reset_test_state(void)
{
    avic_bacnet_segmented_ack_set_test_transport(
        test_get_my_address, test_send_pdu);
    avic_bacnet_segmented_ack_clear_for_test();
    SegmentAck_Count = 0;
    memset(Last_SegmentAck, 0, sizeof(Last_SegmentAck));
}

static int test_reassembles_across_ack_windows(void)
{
    BACNET_ADDRESS source = test_source(1);
    uint8_t *complete = NULL;
    uint16_t complete_length = 0;
    uint8_t service = 0;
    const uint8_t first[] = { 'A', 'B' };
    const uint8_t second[] = { 'C', 'D' };
    const uint8_t third[] = { 'E', 'F' };

    reset_test_state();
    CHECK(append_segment(&source, 7, 0, 2, 14, first, sizeof(first), true,
        &complete, &complete_length, &service) == 0);
    CHECK(SegmentAck_Count == 0);
    CHECK(append_segment(&source, 7, 1, 2, 14, second, sizeof(second), true,
        &complete, &complete_length, &service) == 0);
    CHECK(SegmentAck_Count == 1);
    CHECK(Last_SegmentAck[0] == PDU_TYPE_SEGMENT_ACK);
    CHECK(Last_SegmentAck[1] == 7 && Last_SegmentAck[2] == 1);
    CHECK(Last_SegmentAck[3] == 2);
    CHECK(append_segment(&source, 7, 2, 2, 14, third, sizeof(third), false,
        &complete, &complete_length, &service) == 1);
    CHECK(SegmentAck_Count == 2);
    CHECK(Last_SegmentAck[2] == 2);
    CHECK(complete_length == 6);
    CHECK(memcmp(complete, "ABCDEF", 6) == 0);
    CHECK(service == 14);
    return 0;
}

static int test_duplicate_and_out_of_order_segments(void)
{
    BACNET_ADDRESS source = test_source(2);
    uint8_t *complete = NULL;
    uint16_t complete_length = 0;
    uint8_t service = 0;
    const uint8_t first[] = { 'A' };
    const uint8_t second[] = { 'B' };
    const uint8_t third[] = { 'C' };

    reset_test_state();
    CHECK(append_segment(&source, 8, 0, 4, 14, first, 1, true,
        &complete, &complete_length, &service) == 0);
    CHECK(append_segment(&source, 8, 0, 4, 14, first, 1, true,
        &complete, &complete_length, &service) == 0);
    CHECK(Last_SegmentAck[0] == PDU_TYPE_SEGMENT_ACK);
    CHECK(Last_SegmentAck[2] == 0);
    CHECK(append_segment(&source, 8, 2, 4, 14, third, 1, true,
        &complete, &complete_length, &service) == 0);
    CHECK(Last_SegmentAck[0] == (PDU_TYPE_SEGMENT_ACK | BIT(1)));
    CHECK(Last_SegmentAck[2] == 0);
    CHECK(append_segment(&source, 8, 1, 4, 14, second, 1, false,
        &complete, &complete_length, &service) == 1);
    CHECK(complete_length == 2);
    CHECK(memcmp(complete, "AB", 2) == 0);
    return 0;
}

static int test_service_mismatch_and_source_restart(void)
{
    BACNET_ADDRESS source_a = test_source(3);
    BACNET_ADDRESS source_b = test_source(4);
    uint8_t *complete = NULL;
    uint16_t complete_length = 0;
    uint8_t service = 0;
    const uint8_t a[] = { 'A' };
    const uint8_t b[] = { 'B' };

    reset_test_state();
    CHECK(append_segment(&source_a, 9, 0, 2, 14, a, 1, true,
        &complete, &complete_length, &service) == 0);
    CHECK(append_segment(&source_a, 9, 1, 2, 12, b, 1, false,
        &complete, &complete_length, &service) == -1);
    CHECK(Last_SegmentAck[0] == (PDU_TYPE_SEGMENT_ACK | BIT(1)));
    CHECK(Last_SegmentAck[2] == 0);

    reset_test_state();
    CHECK(append_segment(&source_a, 10, 0, 2, 14, a, 1, true,
        &complete, &complete_length, &service) == 0);
    CHECK(append_segment(&source_b, 10, 0, 2, 14, b, 1, false,
        &complete, &complete_length, &service) == 1);
    CHECK(complete_length == 1 && complete[0] == 'B');
    return 0;
}

static int test_interleaved_peer_transactions(void)
{
    BACNET_ADDRESS source_a = test_source(7);
    BACNET_ADDRESS source_b = test_source(8);
    uint8_t *complete_a = NULL;
    uint8_t *complete_b = NULL;
    uint16_t length_a = 0;
    uint16_t length_b = 0;
    uint8_t service_a = 0;
    uint8_t service_b = 0;
    const uint8_t a0[] = { 'A' };
    const uint8_t a1[] = { 'B' };
    const uint8_t b0[] = { 'X' };
    const uint8_t b1[] = { 'Y' };

    reset_test_state();
    CHECK(append_segment(&source_a, 21, 0, 2, 14, a0, 1, true,
        &complete_a, &length_a, &service_a) == 0);
    CHECK(append_segment(&source_b, 22, 0, 2, 14, b0, 1, true,
        &complete_b, &length_b, &service_b) == 0);
    CHECK(append_segment(&source_a, 21, 1, 2, 14, a1, 1, false,
        &complete_a, &length_a, &service_a) == 1);
    CHECK(length_a == 2 && memcmp(complete_a, "AB", 2) == 0);
    CHECK(service_a == 14);
    /* The completed callback consumes and releases only transaction A. */
    avic_bacnet_segmented_ack_clear_for_test();
    CHECK(append_segment(&source_b, 22, 1, 2, 14, b1, 1, false,
        &complete_b, &length_b, &service_b) == 1);
    CHECK(length_b == 2 && memcmp(complete_b, "XY", 2) == 0);
    CHECK(service_b == 14);
    return 0;
}

static int test_rejects_oversized_and_invalid_first_segment(void)
{
    BACNET_ADDRESS source = test_source(5);
    uint8_t *complete = NULL;
    uint16_t complete_length = 0;
    uint8_t service = 0;
    uint8_t *large = malloc(60000u);
    const uint8_t one = 1;

    CHECK(large != NULL);
    memset(large, 0x5a, 60000u);
    reset_test_state();
    CHECK(append_segment(&source, 11, 5, 2, 14, &one, 1, true,
        &complete, &complete_length, &service) == 0);
    CHECK(Last_SegmentAck[0] == (PDU_TYPE_SEGMENT_ACK | BIT(1)));
    CHECK(Last_SegmentAck[2] == 0xff);
    reset_test_state();
    CHECK(append_segment(&source, 11, 0, 2, 14, large, 60000u, true,
        &complete, &complete_length, &service) == 0);
    CHECK(append_segment(&source, 11, 1, 2, 14, &one, 1, false,
        &complete, &complete_length, &service) == -1);
    CHECK(Last_SegmentAck[0] == (PDU_TYPE_SEGMENT_ACK | BIT(1)));
    free(large);
    return 0;
}

static int test_sequence_wrap_and_window_clamp(void)
{
    BACNET_ADDRESS source = test_source(6);
    uint8_t *complete = NULL;
    uint16_t complete_length = 0;
    uint8_t service = 0;
    unsigned i;

    reset_test_state();
    for (i = 0; i < 256; i++) {
        CHECK(append_segment(&source, 12, (uint8_t)i, 127, 14, NULL, 0,
            true, &complete, &complete_length, &service) == 0);
    }
    CHECK(append_segment(&source, 12, 0, 0, 14, NULL, 0, false,
        &complete, &complete_length, &service) == 1);
    CHECK(complete_length == 0);
    CHECK(service == 14);
    CHECK(Last_SegmentAck[0] == PDU_TYPE_SEGMENT_ACK);
    CHECK(Last_SegmentAck[3] == 127);
    return 0;
}

int main(void)
{
    CHECK(test_reassembles_across_ack_windows() == 0);
    CHECK(test_duplicate_and_out_of_order_segments() == 0);
    CHECK(test_service_mismatch_and_source_restart() == 0);
    CHECK(test_interleaved_peer_transactions() == 0);
    CHECK(test_rejects_oversized_and_invalid_first_segment() == 0);
    CHECK(test_sequence_wrap_and_window_clamp() == 0);
    puts("BACnet segmented ComplexACK reassembly: PASS");
    return 0;
}
