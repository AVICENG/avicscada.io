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

int main(void)
{
    test_read_stream_request();
    test_read_record_access_is_rejected();
    test_read_rejects_negative_position_and_large_count();
    test_write_stream_request_preserves_payload();
    test_write_rejects_record_and_negative_append_sentinel();
    puts("BACnet server Atomic File APDU decoder tests passed");
    return 0;
}
