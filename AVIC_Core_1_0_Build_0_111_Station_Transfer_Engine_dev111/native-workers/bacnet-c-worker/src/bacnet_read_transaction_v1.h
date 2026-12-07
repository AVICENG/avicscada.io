#ifndef AVIC_BACNET_READ_TRANSACTION_V1_H
#define AVIC_BACNET_READ_TRANSACTION_V1_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_BACNET_READ_DATA_MAX 1024u

typedef enum avic_bacnet_read_state {
    AVIC_BACNET_READ_PENDING = 0,
    AVIC_BACNET_READ_SUCCESS = 1,
    AVIC_BACNET_READ_MALFORMED_ACK = -1,
    AVIC_BACNET_READ_ERROR = -2,
    AVIC_BACNET_READ_ABORT = -3,
    AVIC_BACNET_READ_REJECT = -4,
    AVIC_BACNET_READ_TSM_TIMEOUT = -5,
    AVIC_BACNET_READ_CLOCK_FAILURE = -6
} avic_bacnet_read_state;

typedef struct avic_bacnet_read_transaction {
    uint8_t invoke_id;
    uint32_t expected_object_type;
    uint32_t expected_object_instance;
    uint32_t expected_property_id;
    uint32_t expected_array_index;
    int state;
    uint8_t data[AVIC_BACNET_READ_DATA_MAX];
    size_t data_length;
    unsigned error_class;
    unsigned error_code;
    unsigned abort_reason;
    unsigned reject_reason;
} avic_bacnet_read_transaction;

void avic_bacnet_read_transaction_init(avic_bacnet_read_transaction *tx);
int avic_bacnet_read_transaction_begin(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id,
    uint32_t object_type, uint32_t object_instance,
    uint32_t property_id, uint32_t array_index);
int avic_bacnet_read_transaction_matches(
    const avic_bacnet_read_transaction *tx, uint8_t invoke_id);
int avic_bacnet_read_transaction_ack(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id,
    uint32_t object_type, uint32_t object_instance,
    uint32_t property_id, uint32_t array_index,
    const uint8_t *data, size_t data_length);
int avic_bacnet_read_transaction_error(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id,
    unsigned error_class, unsigned error_code);
int avic_bacnet_read_transaction_abort(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id, unsigned reason);
int avic_bacnet_read_transaction_reject(
    avic_bacnet_read_transaction *tx, uint8_t invoke_id, unsigned reason);
int avic_bacnet_read_transaction_fail(
    avic_bacnet_read_transaction *tx, avic_bacnet_read_state failure);

#ifdef __cplusplus
}
#endif
#endif
