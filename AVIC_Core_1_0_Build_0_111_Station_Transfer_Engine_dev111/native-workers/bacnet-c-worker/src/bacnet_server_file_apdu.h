/*
 * BACnet Atomic File request decoding for the AVIC Rust-owned File service.
 *
 * This module deliberately does not access bacfile_* or any local C file store.
 * It decodes the wire request into a bounded view for the Rust Station service.
 * The caller must still obtain a Rust response before encoding/sending an ACK.
 */
#ifndef AVIC_BACNET_SERVER_FILE_APDU_H
#define AVIC_BACNET_SERVER_FILE_APDU_H

#include <stddef.h>
#include <stdint.h>

#include "bacnet/arf.h"
#include "bacnet/awf.h"

typedef enum {
    AVIC_BACNET_FILE_READ = 1,
    AVIC_BACNET_FILE_WRITE = 2
} avic_bacnet_file_operation_t;

typedef enum {
    AVIC_BACNET_FILE_DECODE_OK = 0,
    AVIC_BACNET_FILE_DECODE_INVALID_ARGUMENT,
    AVIC_BACNET_FILE_DECODE_INVALID_ENCODING,
    AVIC_BACNET_FILE_DECODE_INCONSISTENT_OBJECT_TYPE,
    AVIC_BACNET_FILE_DECODE_ACCESS_METHOD_MISMATCH,
    AVIC_BACNET_FILE_DECODE_INVALID_START_POSITION,
    AVIC_BACNET_FILE_DECODE_TRANSFER_TOO_LARGE
} avic_bacnet_file_decode_status_t;

typedef struct {
    avic_bacnet_file_operation_t operation;
    uint16_t object_type;
    uint32_t object_instance;
    int32_t start_position;
    uint32_t requested_octet_count;
    const uint8_t *file_data;
    size_t file_data_length;
} avic_bacnet_file_request_t;

typedef enum {
    AVIC_BACNET_FILE_ENCODE_OK = 0,
    AVIC_BACNET_FILE_ENCODE_INVALID_ARGUMENT,
    AVIC_BACNET_FILE_ENCODE_INVALID_POSITION,
    AVIC_BACNET_FILE_ENCODE_TRANSFER_TOO_LARGE,
    AVIC_BACNET_FILE_ENCODE_BUFFER_TOO_SMALL,
    AVIC_BACNET_FILE_ENCODE_FAILED
} avic_bacnet_file_encode_status_t;

/* Atomic File ACK payloads do not repeat the Object Identifier; it is
 * correlated with the original confirmed request/invoke ID. */
typedef struct {
    uint32_t start_position;
    const uint8_t *file_data;
    size_t file_data_length;
    int end_of_file;
} avic_bacnet_file_read_ack_t;

typedef struct {
    uint32_t start_position;
} avic_bacnet_file_write_ack_t;

avic_bacnet_file_encode_status_t avic_bacnet_encode_atomic_read_file_ack(
    uint8_t *apdu,
    size_t apdu_capacity,
    uint8_t invoke_id,
    const avic_bacnet_file_read_ack_t *ack,
    size_t *encoded_length);

avic_bacnet_file_encode_status_t avic_bacnet_encode_atomic_write_file_ack(
    uint8_t *apdu,
    size_t apdu_capacity,
    uint8_t invoke_id,
    const avic_bacnet_file_write_ack_t *ack,
    size_t *encoded_length);

avic_bacnet_file_decode_status_t avic_bacnet_decode_atomic_read_file(
    const uint8_t *service_request,
    uint16_t service_len,
    BACNET_ATOMIC_READ_FILE_DATA *decoded_storage,
    avic_bacnet_file_request_t *request);

avic_bacnet_file_decode_status_t avic_bacnet_decode_atomic_write_file(
    const uint8_t *service_request,
    uint16_t service_len,
    BACNET_ATOMIC_WRITE_FILE_DATA *decoded_storage,
    avic_bacnet_file_request_t *request);

#endif
