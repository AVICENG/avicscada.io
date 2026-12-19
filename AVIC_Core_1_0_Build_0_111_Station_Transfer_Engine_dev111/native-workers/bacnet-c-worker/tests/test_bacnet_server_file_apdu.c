#include "bacnet_server_file_apdu.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "bacnet/bacdef.h"
#include "bacnet/bacstr.h"

static size_t encode_read(
    BACNET_ATOMIC_READ_FILE_DATA *data, uint8_t *buffer, size_t capacity)
{
    return atomicreadfile_service_request_encode(buffer, capacity, data);
}

static int encode_write(
    BACNET_ATOMIC_WRITE_FILE_DATA *data, uint8_t *buffer, size_t capacity)
{
    return atomicwritefile_service_request_encode(buffer, capacity, data);
}

static void test_read_stream_request(void)
{
    BACNET_ATOMIC_READ_FILE_DATA source = { 0 };
    BACNET_ATOMIC_READ_FILE_DATA storage = { 0 };
    avic_bacnet_file_request_t request = { 0 };
    uint8_t encoded[512] = { 0 };
    size_t length;

    source.object_type = OBJECT_FILE;
    source.object_instance = 17;
    source.access = FILE_STREAM_ACCESS;
    source.type.stream.fileStartPosition = 12;
    source.type.stream.requestedOctetCount = 64;
    length = encode_read(&source, encoded, sizeof(encoded));
    assert(length > 0 && length <= sizeof(encoded));

    assert(avic_bacnet_decode_atomic_read_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_OK);
    assert(request.operation == AVIC_BACNET_FILE_READ);
    assert(request.object_type == OBJECT_FILE);
    assert(request.object_instance == 17);
    assert(request.start_position == 12);
    assert(request.requested_octet_count == 64);
    assert(request.file_data == NULL);
    assert(request.file_data_length == 0);
}

static void test_read_record_access_is_rejected(void)
{
    BACNET_ATOMIC_READ_FILE_DATA source = { 0 };
    BACNET_ATOMIC_READ_FILE_DATA storage = { 0 };
    avic_bacnet_file_request_t request = { 0 };
    uint8_t encoded[512] = { 0 };
    size_t length;

    source.object_type = OBJECT_FILE;
    source.object_instance = 17;
    source.access = FILE_RECORD_ACCESS;
    source.type.record.fileStartRecord = 0;
    source.type.record.RecordCount = 2;
    length = encode_read(&source, encoded, sizeof(encoded));
    assert(length > 0 && length <= sizeof(encoded));

    assert(avic_bacnet_decode_atomic_read_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_ACCESS_METHOD_MISMATCH);
}

static void test_read_rejects_negative_position_and_large_count(void)
{
    BACNET_ATOMIC_READ_FILE_DATA source = { 0 };
    BACNET_ATOMIC_READ_FILE_DATA storage = { 0 };
    avic_bacnet_file_request_t request = { 0 };
    uint8_t encoded[512] = { 0 };
    size_t length;

    source.object_type = OBJECT_FILE;
    source.object_instance = 17;
    source.access = FILE_STREAM_ACCESS;
    source.type.stream.fileStartPosition = -1;
    source.type.stream.requestedOctetCount = 1;
    length = encode_read(&source, encoded, sizeof(encoded));
    assert(length > 0);
    assert(avic_bacnet_decode_atomic_read_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_INVALID_START_POSITION);

    source.type.stream.fileStartPosition = 0;
    source.type.stream.requestedOctetCount =
        (BACNET_UNSIGNED_INTEGER)octetstring_capacity(&storage.fileData[0]) + 1u;
    length = encode_read(&source, encoded, sizeof(encoded));
    assert(length > 0);
    assert(avic_bacnet_decode_atomic_read_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_TRANSFER_TOO_LARGE);
}

static void test_write_stream_request_preserves_payload(void)
{
    static const uint8_t payload[] = { 0x10, 0x20, 0x30, 0x40 };
    BACNET_ATOMIC_WRITE_FILE_DATA source = { 0 };
    BACNET_ATOMIC_WRITE_FILE_DATA storage = { 0 };
    avic_bacnet_file_request_t request = { 0 };
    uint8_t encoded[512] = { 0 };
    int length;

    source.object_type = OBJECT_FILE;
    source.object_instance = 23;
    source.access = FILE_STREAM_ACCESS;
    source.type.stream.fileStartPosition = 8;
    assert(octetstring_init(
        &source.fileData[0], payload, sizeof(payload)));
    length = encode_write(&source, encoded, sizeof(encoded));
    assert(length > 0 && (size_t)length <= sizeof(encoded));

    assert(avic_bacnet_decode_atomic_write_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_OK);
    assert(request.operation == AVIC_BACNET_FILE_WRITE);
    assert(request.object_type == OBJECT_FILE);
    assert(request.object_instance == 23);
    assert(request.start_position == 8);
    assert(request.file_data_length == sizeof(payload));
    assert(request.requested_octet_count == sizeof(payload));
    assert(memcmp(request.file_data, payload, sizeof(payload)) == 0);
}

static void test_write_accepts_empty_stream_payload_without_null_dereference(void)
{
    BACNET_ATOMIC_WRITE_FILE_DATA source = { 0 };
    BACNET_ATOMIC_WRITE_FILE_DATA storage = { 0 };
    avic_bacnet_file_request_t request = { 0 };
    uint8_t encoded[512] = { 0 };
    int length;

    source.object_type = OBJECT_FILE;
    source.object_instance = 23;
    source.access = FILE_STREAM_ACCESS;
    source.type.stream.fileStartPosition = 0;
    assert(octetstring_init(&source.fileData[0], NULL, 0));
    length = encode_write(&source, encoded, sizeof(encoded));
    assert(length > 0);
    assert(avic_bacnet_decode_atomic_write_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_OK);
    assert(request.operation == AVIC_BACNET_FILE_WRITE);
    assert(request.start_position == 0);
    assert(request.file_data_length == 0u);
    assert(request.requested_octet_count == 0u);
}

static void test_write_rejects_record_and_negative_append_sentinel(void)
{
    BACNET_ATOMIC_WRITE_FILE_DATA source = { 0 };
    BACNET_ATOMIC_WRITE_FILE_DATA storage = { 0 };
    avic_bacnet_file_request_t request = { 0 };
    uint8_t encoded[512] = { 0 };
    int length;

    source.object_type = OBJECT_FILE;
    source.object_instance = 23;
    source.access = FILE_RECORD_ACCESS;
    source.type.record.fileStartRecord = 0;
    assert(octetstring_init(&source.fileData[0], NULL, 0));
    length = encode_write(&source, encoded, sizeof(encoded));
    assert(length > 0);
    assert(avic_bacnet_decode_atomic_write_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_ACCESS_METHOD_MISMATCH);

    source.access = FILE_STREAM_ACCESS;
    source.type.stream.fileStartPosition = -1;
    length = encode_write(&source, encoded, sizeof(encoded));
    assert(length > 0);
    assert(avic_bacnet_decode_atomic_write_file(
               encoded, (uint16_t)length, &storage, &request) ==
        AVIC_BACNET_FILE_DECODE_INVALID_START_POSITION);
}


static void test_read_ack_encoding_round_trips_rust_response(void)
{
    static const uint8_t payload[] = { 0xA1, 0xB2, 0xC3 };
    avic_bacnet_file_read_ack_t ack = {
        .start_position = 9,
        .file_data = payload,
        .file_data_length = sizeof(payload),
        .end_of_file = 1
    };
    BACNET_ATOMIC_READ_FILE_DATA decoded = { 0 };
    uint8_t apdu[MAX_NPDU] = { 0 };
    uint8_t invoke_id = 0;
    size_t encoded_length = 0;

    assert(avic_bacnet_encode_atomic_read_file_ack(
               apdu, sizeof(apdu), 71, &ack, &encoded_length) ==
        AVIC_BACNET_FILE_ENCODE_OK);
    assert(encoded_length > 0 && encoded_length <= sizeof(apdu));
    assert(arf_ack_decode_apdu(
               apdu, (unsigned)encoded_length, &invoke_id, &decoded) > 0);
    assert(invoke_id == 71);
    assert(decoded.type.stream.fileStartPosition == 9);
    assert(decoded.endOfFile);
    assert(octetstring_length(&decoded.fileData[0]) == sizeof(payload));
    assert(memcmp(
               octetstring_value_const(&decoded.fileData[0]),
               payload,
               sizeof(payload)) == 0);
}

static void test_write_ack_encoding_round_trips_rust_response(void)
{
    avic_bacnet_file_write_ack_t ack = {
        .start_position = 17
    };
    BACNET_ATOMIC_WRITE_FILE_DATA decoded = { 0 };
    uint8_t apdu[MAX_NPDU] = { 0 };
    uint8_t invoke_id = 0;
    size_t encoded_length = 0;

    assert(avic_bacnet_encode_atomic_write_file_ack(
               apdu, sizeof(apdu), 72, &ack, &encoded_length) ==
        AVIC_BACNET_FILE_ENCODE_OK);
    assert(encoded_length > 0 && encoded_length <= sizeof(apdu));
    assert(awf_ack_decode_apdu(
               apdu, (unsigned)encoded_length, &invoke_id, &decoded) > 0);
    assert(invoke_id == 72);
    assert(decoded.type.stream.fileStartPosition == 17);
}

static void test_ack_encoders_reject_invalid_bounds(void)
{
    avic_bacnet_file_read_ack_t read_ack = {
        .start_position = 0,
        .file_data = NULL,
        .file_data_length = 0,
        .end_of_file = 1
    };
    avic_bacnet_file_write_ack_t write_ack = {
        .start_position = (uint32_t)INT32_MAX + 1u
    };
    uint8_t apdu[8] = { 0 };
    size_t encoded_length = 99u;

    assert(avic_bacnet_encode_atomic_read_file_ack(
               apdu, sizeof(apdu), 1, &read_ack, &encoded_length) ==
        AVIC_BACNET_FILE_ENCODE_BUFFER_TOO_SMALL);
    assert(encoded_length == 0u);
    assert(avic_bacnet_encode_atomic_write_file_ack(
               apdu, sizeof(apdu), 1, &write_ack, &encoded_length) ==
        AVIC_BACNET_FILE_ENCODE_INVALID_POSITION);
}

int main(void)
{
    test_read_stream_request();
    test_read_record_access_is_rejected();
    test_read_rejects_negative_position_and_large_count();
    test_write_stream_request_preserves_payload();
    test_write_rejects_record_and_negative_append_sentinel();
    test_write_accepts_empty_stream_payload_without_null_dereference();
    test_read_ack_encoding_round_trips_rust_response();
    test_write_ack_encoding_round_trips_rust_response();
    test_ack_encoders_reject_invalid_bounds();
    puts("BACnet server Atomic File APDU codec tests passed");
    return 0;
}
