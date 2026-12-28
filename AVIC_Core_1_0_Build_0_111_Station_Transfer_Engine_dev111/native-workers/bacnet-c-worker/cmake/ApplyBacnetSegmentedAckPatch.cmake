if(NOT DEFINED bacnet_stack_SOURCE_DIR OR NOT EXISTS "${bacnet_stack_SOURCE_DIR}/src/bacnet/basic/service/h_apdu.c")
  message(FATAL_ERROR "Pinned BACnet Stack source is unavailable for AVIC segmented-ACK patch")
endif()

set(_avic_h_apdu "${bacnet_stack_SOURCE_DIR}/src/bacnet/basic/service/h_apdu.c")
file(READ "${_avic_h_apdu}" _avic_h_content)
if(NOT _avic_h_content MATCHES "AVIC_SEGMENTED_ACK_REASSEMBLY")
  set(_avic_h_includes [=[
#include "bacnet/basic/tsm/tsm.h"
#include "bacnet/npdu.h"
#include "bacnet/datalink/datalink.h"
]=])
  set(_avic_h_includes_new [=[
#include "bacnet/basic/tsm/tsm.h"
#include "bacnet/npdu.h"
#include "bacnet/datalink/datalink.h"
#include <string.h>
#include <time.h>
]=])
  if(NOT _avic_h_content MATCHES "#include \"bacnet/datalink/datalink.h\"")
    string(REPLACE "#include \"bacnet/basic/tsm/tsm.h\"" "${_avic_h_includes_new}" _avic_h_content "${_avic_h_content}")
  endif()

  set(_avic_h_anchor "static uint8_t Local_Network_Priority; /* Fixing test 10.1.2 Network priority */")
  set(_avic_h_code [=[
static uint8_t Local_Network_Priority; /* Fixing test 10.1.2 Network priority */

/* AVIC_SEGMENTED_ACK_REASSEMBLY
 * The upstream stack decodes each ComplexACK segment independently and frees
 * its TSM invoke ID after the first segment. Reassemble a bounded segmented
 * response before dispatching it to the existing service decoder.
 */
#define AVIC_SEGMENTED_ACK_MAX_BYTES 60000u
typedef struct {
    bool active;
    BACNET_ADDRESS source;
    uint8_t invoke_id;
    uint8_t service_choice;
    uint8_t expected_sequence;
    uint8_t window_size;
    uint8_t segments_in_window;
    size_t length;
    time_t last_activity;
    uint8_t data[AVIC_SEGMENTED_ACK_MAX_BYTES];
} AVIC_SEGMENTED_ACK_STATE;
#define AVIC_SEGMENTED_ACK_MAX_TRANSACTIONS 16u
static AVIC_SEGMENTED_ACK_STATE Avic_Segmented_Acks[AVIC_SEGMENTED_ACK_MAX_TRANSACTIONS];
static int Avic_Segmented_Ack_Completed_Slot = -1;
static uint32_t Avic_Segmented_Ack_Reassembled_Count;
#ifdef AVIC_SEGMENTED_ACK_TESTING
static void (*Avic_Segmented_Ack_Test_Get_Address)(BACNET_ADDRESS *);
static int (*Avic_Segmented_Ack_Test_Send_Pdu)(
    BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned);

void avic_bacnet_segmented_ack_set_test_transport(
    void (*get_address)(BACNET_ADDRESS *),
    int (*send_pdu)(BACNET_ADDRESS *, BACNET_NPDU_DATA *, uint8_t *, unsigned))
{
    Avic_Segmented_Ack_Test_Get_Address = get_address;
    Avic_Segmented_Ack_Test_Send_Pdu = send_pdu;
}
#endif

uint32_t avic_bacnet_segmented_ack_reassembled_count(void)
{
    return Avic_Segmented_Ack_Reassembled_Count;
}

static bool avic_segment_source_equal(
    const BACNET_ADDRESS *left, const BACNET_ADDRESS *right)
{
    if (!left || !right || left->len > MAX_MAC_LEN ||
        right->len > MAX_MAC_LEN || left->mac_len > MAX_MAC_LEN ||
        right->mac_len > MAX_MAC_LEN) {
        return false;
    }
    return left->net == right->net && left->len == right->len &&
        left->mac_len == right->mac_len &&
        memcmp(left->adr, right->adr, left->len) == 0 &&
        memcmp(left->mac, right->mac, left->mac_len) == 0;
}

static bool avic_send_segment_ack(
    BACNET_ADDRESS *destination, uint8_t invoke_id, uint8_t sequence,
    uint8_t window_size, bool negative)
{
    uint8_t packet[MAX_PDU] = { 0 };
    BACNET_ADDRESS local_address = { 0 };
    BACNET_NPDU_DATA npdu_data;
    int npdu_length;
    if (!destination || window_size == 0u || window_size > 127u) {
        return false;
    }
#ifdef AVIC_SEGMENTED_ACK_TESTING
    if (Avic_Segmented_Ack_Test_Get_Address != NULL) {
        Avic_Segmented_Ack_Test_Get_Address(&local_address);
    } else
#endif
    {
        datalink_get_my_address(&local_address);
    }
    npdu_encode_npdu_data(&npdu_data, false, MESSAGE_PRIORITY_NORMAL);
    npdu_length = npdu_encode_pdu(
        packet, destination, &local_address, &npdu_data);
    if (npdu_length <= 0 || (size_t)npdu_length + 4u > sizeof(packet)) {
        return false;
    }
    packet[npdu_length] = (uint8_t)(PDU_TYPE_SEGMENT_ACK |
        (negative ? BIT(1) : 0u));
    packet[npdu_length + 1] = invoke_id;
    packet[npdu_length + 2] = sequence;
    packet[npdu_length + 3] = window_size;
#ifdef AVIC_SEGMENTED_ACK_TESTING
    if (Avic_Segmented_Ack_Test_Send_Pdu != NULL) {
        return Avic_Segmented_Ack_Test_Send_Pdu(
            destination, &npdu_data, packet, (unsigned)npdu_length + 4u) > 0;
    }
#endif
    return datalink_send_pdu(
        destination, &npdu_data, packet, npdu_length + 4) > 0;
}

/* Returns 1 when complete, 0 while awaiting more segments, and -1 on invalid
 * or oversized data. Each ComplexACK segment carries the service choice. */
static int avic_segmented_ack_append(
    BACNET_ADDRESS *source, uint8_t invoke_id, uint8_t sequence,
    uint8_t proposed_window, uint8_t service_choice,
    const uint8_t *segment_data, uint16_t segment_length, bool more_follows,
    uint8_t **complete_data, uint16_t *complete_length,
    uint8_t *complete_service_choice)
{
    uint8_t window_size = proposed_window;
    AVIC_SEGMENTED_ACK_STATE *state = NULL;
    size_t free_slot = AVIC_SEGMENTED_ACK_MAX_TRANSACTIONS;
    time_t now = time(NULL);
    if (!source || !complete_data || !complete_length ||
        !complete_service_choice || (segment_length > 0u && !segment_data)) {
        return -1;
    }
    Avic_Segmented_Ack_Completed_Slot = -1;
    if (window_size == 0u) window_size = 1u;
    if (window_size > 127u) window_size = 127u;

    /* Niagara permits concurrent confirmed requests. Keep each peer/invoke
     * transaction isolated so interleaved ComplexACKs cannot corrupt data. */
    for (size_t i = 0u; i < AVIC_SEGMENTED_ACK_MAX_TRANSACTIONS; ++i) {
        AVIC_SEGMENTED_ACK_STATE *candidate = &Avic_Segmented_Acks[i];
        if (candidate->active && now != (time_t)-1 &&
            candidate->last_activity != (time_t)-1 &&
            now > candidate->last_activity && now - candidate->last_activity > 30) {
            memset(candidate, 0, sizeof(*candidate));
        }
        if (candidate->active && candidate->invoke_id == invoke_id &&
            avic_segment_source_equal(&candidate->source, source)) {
            state = candidate;
            Avic_Segmented_Ack_Completed_Slot = (int)i;
            break;
        }
        if (!candidate->active && free_slot == AVIC_SEGMENTED_ACK_MAX_TRANSACTIONS) {
            free_slot = i;
        }
    }
    if (state == NULL) {
        if (sequence != 0u || free_slot == AVIC_SEGMENTED_ACK_MAX_TRANSACTIONS) {
            (void)avic_send_segment_ack(source, invoke_id, 0xffu, window_size, true);
            return sequence == 0u ? -1 : 0;
        }
        state = &Avic_Segmented_Acks[free_slot];
        memset(state, 0, sizeof(*state));
        state->active = true;
        state->source = *source;
        state->invoke_id = invoke_id;
        state->service_choice = service_choice;
        state->window_size = window_size;
        Avic_Segmented_Ack_Completed_Slot = (int)free_slot;
    }
    state->last_activity = now;
    if (state->service_choice != service_choice) {
        (void)avic_send_segment_ack(source, invoke_id,
            (uint8_t)(state->expected_sequence - 1u), state->window_size, true);
        memset(state, 0, sizeof(*state));
        Avic_Segmented_Ack_Completed_Slot = -1;
        return -1;
    }
    if (sequence != state->expected_sequence) {
        uint8_t last_good = (uint8_t)(state->expected_sequence - 1u);
        bool duplicate = sequence == last_good;
        (void)avic_send_segment_ack(source, invoke_id, last_good,
            state->window_size, !duplicate);
        return 0;
    }
    if ((size_t)segment_length > AVIC_SEGMENTED_ACK_MAX_BYTES - state->length) {
        (void)avic_send_segment_ack(source, invoke_id,
            (uint8_t)(state->expected_sequence - 1u), state->window_size, true);
        memset(state, 0, sizeof(*state));
        Avic_Segmented_Ack_Completed_Slot = -1;
        return -1;
    }
    if (segment_length > 0u) {
        memcpy(state->data + state->length, segment_data, segment_length);
        state->length += segment_length;
    }
    state->expected_sequence = (uint8_t)(sequence + 1u);
    state->segments_in_window++;
    if (state->segments_in_window >= state->window_size || !more_follows) {
        if (!avic_send_segment_ack(source, invoke_id, sequence, state->window_size, false)) {
            memset(state, 0, sizeof(*state));
            Avic_Segmented_Ack_Completed_Slot = -1;
            return -1;
        }
        state->segments_in_window = 0u;
    }
    if (more_follows) return 0;
    if (state->length > UINT16_MAX) {
        memset(state, 0, sizeof(*state));
        Avic_Segmented_Ack_Completed_Slot = -1;
        return -1;
    }
    *complete_data = state->data;
    *complete_length = (uint16_t)state->length;
    *complete_service_choice = state->service_choice;
    if (Avic_Segmented_Ack_Reassembled_Count < UINT32_MAX) {
        Avic_Segmented_Ack_Reassembled_Count++;
    }
    return 1;
}

static void avic_segmented_ack_clear(void)
{
    if (Avic_Segmented_Ack_Completed_Slot >= 0 &&
        (size_t)Avic_Segmented_Ack_Completed_Slot < AVIC_SEGMENTED_ACK_MAX_TRANSACTIONS) {
        memset(&Avic_Segmented_Acks[Avic_Segmented_Ack_Completed_Slot], 0,
            sizeof(Avic_Segmented_Acks[0]));
    }
    Avic_Segmented_Ack_Completed_Slot = -1;
}

#ifdef AVIC_SEGMENTED_ACK_TESTING
int avic_bacnet_segmented_ack_append_for_test(
    BACNET_ADDRESS *source, uint8_t invoke_id, uint8_t sequence,
    uint8_t proposed_window, uint8_t service_choice,
    const uint8_t *segment_data, uint16_t segment_length, bool more_follows,
    uint8_t **complete_data, uint16_t *complete_length,
    uint8_t *complete_service_choice)
{
    return avic_segmented_ack_append(source, invoke_id, sequence,
        proposed_window, service_choice, segment_data, segment_length,
        more_follows, complete_data, complete_length,
        complete_service_choice);
}

void avic_bacnet_segmented_ack_clear_for_test(void)
{
    memset(Avic_Segmented_Acks, 0, sizeof(Avic_Segmented_Acks));
    Avic_Segmented_Ack_Completed_Slot = -1;
}
#endif

]=])
  if(NOT _avic_h_content MATCHES "static uint8_t Local_Network_Priority")
    message(FATAL_ERROR "AVIC segmented-ACK patch anchor not found in h_apdu.c")
  endif()
  string(REPLACE "${_avic_h_anchor}" "${_avic_h_code}" _avic_h_content "${_avic_h_content}")

  set(_avic_complex_ack_old [=[
        case PDU_TYPE_COMPLEX_ACK:
            if (apdu_len < 3) {
                break;
            }
            service_ack_data.segmented_message =
                (apdu[0] & BIT(3)) ? true : false;
            service_ack_data.more_follows = (apdu[0] & BIT(2)) ? true : false;
            invoke_id = service_ack_data.invoke_id = apdu[1];
            len = 2;
            if (service_ack_data.segmented_message) {
                if (apdu_len < 5) {
                    break;
                }
                service_ack_data.sequence_number = apdu[len++];
                service_ack_data.proposed_window_number = apdu[len++];
            }
            service_choice = apdu[len++];
            /* prepare the service request buffer and length */
            service_request_len = apdu_len - (uint16_t)len;
            service_request = &apdu[len];
            if (!apdu_confirmed_simple_ack_service(service_choice)) {
                if (tsm_invoke_id_source_match(invoke_id, src)) {
                    if (service_choice < MAX_BACNET_CONFIRMED_SERVICE) {
                        if (Confirmed_ACK_Function[service_choice].complex !=
                            NULL) {
                            Confirmed_ACK_Function[service_choice].complex(
                                service_request, service_request_len, src,
                                &service_ack_data);
                        }
                    }
                    tsm_free_invoke_id(invoke_id);
                }
            }
            break;
]=])
  set(_avic_complex_ack_new [=[
        case PDU_TYPE_COMPLEX_ACK:
            if (apdu_len < 3) {
                break;
            }
            service_ack_data.segmented_message =
                (apdu[0] & BIT(3)) ? true : false;
            service_ack_data.more_follows = (apdu[0] & BIT(2)) ? true : false;
            invoke_id = service_ack_data.invoke_id = apdu[1];
            len = 2;
            if (service_ack_data.segmented_message) {
                uint8_t *complete_data = NULL;
                uint16_t complete_length = 0u;
                uint8_t complete_service_choice = 0u;
                int segment_status;
                if (apdu_len < 6u) {
                    break;
                }
                service_ack_data.sequence_number = apdu[3];
                service_ack_data.proposed_window_number = apdu[4];
                service_choice = apdu[5];
                /* Validate the outstanding TSM transaction before allocating
                 * reassembly state or sending a SegmentACK to this peer. */
                if (!tsm_invoke_id_source_match(invoke_id, src)) {
                    break;
                }
                segment_status = avic_segmented_ack_append(
                    src, invoke_id, service_ack_data.sequence_number,
                    service_ack_data.proposed_window_number, service_choice,
                    &apdu[6], (uint16_t)(apdu_len - 6u),
                    service_ack_data.more_follows, &complete_data,
                    &complete_length, &complete_service_choice);
                if (segment_status <= 0) {
                    break;
                }
                service_request = complete_data;
                service_request_len = complete_length;
                service_choice = complete_service_choice;
                service_ack_data.segmented_message = false;
                service_ack_data.more_follows = false;
                len = 6;
            } else {
                len = 2;
                service_choice = apdu[len++];
                service_request_len = apdu_len - (uint16_t)len;
                service_request = &apdu[len];
            }
            if (!apdu_confirmed_simple_ack_service(service_choice)) {
                if (tsm_invoke_id_source_match(invoke_id, src)) {
                    if (service_choice < MAX_BACNET_CONFIRMED_SERVICE) {
                        if (Confirmed_ACK_Function[service_choice].complex !=
                            NULL) {
                            Confirmed_ACK_Function[service_choice].complex(
                                service_request, service_request_len, src,
                                &service_ack_data);
                        }
                    }
                    tsm_free_invoke_id(invoke_id);
                }
            }
            if (len == 6) {
                avic_segmented_ack_clear();
            }
            break;
]=])
  if(NOT _avic_h_content MATCHES "case PDU_TYPE_COMPLEX_ACK:")
    message(FATAL_ERROR "AVIC segmented-ACK ComplexACK case anchor not found")
  endif()
  string(REPLACE "${_avic_complex_ack_old}" "${_avic_complex_ack_new}" _avic_h_content "${_avic_h_content}")
  file(WRITE "${_avic_h_apdu}" "${_avic_h_content}")
endif()

set(_avic_rpm "${bacnet_stack_SOURCE_DIR}/src/bacnet/rpm.c")
file(READ "${_avic_rpm}" _avic_rpm_content)
if(NOT _avic_rpm_content MATCHES "AVIC_ACCEPT_SEGMENTED_COMPLEX_ACK")
  set(_avic_rpm_old [=[
        apdu[0] = PDU_TYPE_CONFIRMED_SERVICE_REQUEST;
        apdu[1] = encode_max_segs_max_apdu(0, MAX_APDU);
]=])
  set(_avic_rpm_new [=[
        /* AVIC_ACCEPT_SEGMENTED_COMPLEX_ACK: receive up to 64 response segments. */
        apdu[0] = PDU_TYPE_CONFIRMED_SERVICE_REQUEST | BIT(1);
        apdu[1] = encode_max_segs_max_apdu(6, MAX_APDU);
]=])
  string(FIND "${_avic_rpm_content}" "${_avic_rpm_old}" _avic_rpm_anchor)
  if(_avic_rpm_anchor EQUAL -1)
    message(FATAL_ERROR "AVIC segmented-ACK RPM request anchor not found")
  endif()
  string(REPLACE "${_avic_rpm_old}" "${_avic_rpm_new}" _avic_rpm_content "${_avic_rpm_content}")
  if(NOT _avic_rpm_content MATCHES "AVIC_ACCEPT_SEGMENTED_COMPLEX_ACK")
    message(FATAL_ERROR "AVIC segmented-ACK RPM patch did not apply")
  endif()
  file(WRITE "${_avic_rpm}" "${_avic_rpm_content}")
endif()
