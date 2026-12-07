#include "bacnet_read_transaction_v1.h"

#include <string.h>

void avic_bacnet_read_transaction_init(avic_bacnet_read_transaction *tx) {
    if (tx) memset(tx, 0, sizeof(*tx));
}

int avic_bacnet_read_transaction_begin(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id,
    uint32_t object_type, uint32_t object_instance,
    uint32_t property_id, uint32_t array_index) {
    if (!tx || invoke_id == 0u) return 0;
    avic_bacnet_read_transaction_init(tx);
    tx->invoke_id = invoke_id;
    tx->expected_object_type = object_type;
    tx->expected_object_instance = object_instance;
    tx->expected_property_id = property_id;
    tx->expected_array_index = array_index;
    tx->state = AVIC_BACNET_READ_PENDING;
    return 1;
}

int avic_bacnet_read_transaction_matches(
    const avic_bacnet_read_transaction *tx, uint8_t invoke_id) {
    return tx && tx->invoke_id != 0u && tx->invoke_id == invoke_id &&
        tx->state == AVIC_BACNET_READ_PENDING;
}

int avic_bacnet_read_transaction_ack(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id,
    uint32_t object_type, uint32_t object_instance,
    uint32_t property_id, uint32_t array_index,
    const uint8_t *data, size_t data_length) {
    if (!avic_bacnet_read_transaction_matches(tx, invoke_id)) return 0;
    if (object_type != tx->expected_object_type ||
        object_instance != tx->expected_object_instance ||
        property_id != tx->expected_property_id ||
        array_index != tx->expected_array_index ||
        !data || data_length == 0u || data_length > sizeof(tx->data)) {
        tx->state = AVIC_BACNET_READ_MALFORMED_ACK;
        return 1;
    }
    memcpy(tx->data, data, data_length);
    tx->data_length = data_length;
    tx->state = AVIC_BACNET_READ_SUCCESS;
    return 1;
}

int avic_bacnet_read_transaction_error(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id,
    unsigned error_class, unsigned error_code) {
    if (!avic_bacnet_read_transaction_matches(tx, invoke_id)) return 0;
    tx->error_class = error_class;
    tx->error_code = error_code;
    tx->state = AVIC_BACNET_READ_ERROR;
    return 1;
}

int avic_bacnet_read_transaction_abort(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id, unsigned reason) {
    if (!avic_bacnet_read_transaction_matches(tx, invoke_id)) return 0;
    tx->abort_reason = reason;
    tx->state = AVIC_BACNET_READ_ABORT;
    return 1;
}

int avic_bacnet_read_transaction_reject(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id, unsigned reason) {
    if (!avic_bacnet_read_transaction_matches(tx, invoke_id)) return 0;
    tx->reject_reason = reason;
    tx->state = AVIC_BACNET_READ_REJECT;
    return 1;
}

int avic_bacnet_read_transaction_fail(
    avic_bacnet_read_transaction *tx, avic_bacnet_read_state failure) {
    if (!tx || tx->state != AVIC_BACNET_READ_PENDING ||
        (failure != AVIC_BACNET_READ_TSM_TIMEOUT &&
         failure != AVIC_BACNET_READ_CLOCK_FAILURE)) return 0;
    tx->state = failure;
    return 1;
}
