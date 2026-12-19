#include "bacnet_server_file_apdu.h"

#include <limits.h>
#include <string.h>

#include "bacnet/bacdef.h"
#include "bacnet/bacstr.h"

static void clear_request(avic_bacnet_file_request_t *request)
{
    memset(request, 0, sizeof(*request));
}

avic_bacnet_file_decode_status_t avic_bacnet_decode_atomic_read_file(
    const uint8_t *service_request,
    uint16_t service_len,
    BACNET_ATOMIC_READ_FILE_DATA *decoded_storage,
    avic_bacnet_file_request_t *request)
{
    uint64_t requested_octets;

    if (!service_request || service_len == 0 || !decoded_storage || !request) {
        return AVIC_BACNET_FILE_DECODE_INVALID_ARGUMENT;
    }
    memset(decoded_storage, 0, sizeof(*decoded_storage));
    clear_request(request);

    if (arf_decode_service_request(
            service_request, (unsigned)service_len, decoded_storage) < 0) {
        return AVIC_BACNET_FILE_DECODE_INVALID_ENCODING;
    }
    if (decoded_storage->object_type != OBJECT_FILE) {
        return AVIC_BACNET_FILE_DECODE_INCONSISTENT_OBJECT_TYPE;
    }
    if (decoded_storage->access != FILE_STREAM_ACCESS) {
        return AVIC_BACNET_FILE_DECODE_ACCESS_METHOD_MISMATCH;
    }
    if (decoded_storage->type.stream.fileStartPosition < 0) {
        return AVIC_BACNET_FILE_DECODE_INVALID_START_POSITION;
    }

    requested_octets =
        (uint64_t)decoded_storage->type.stream.requestedOctetCount;
    if (requested_octets > (uint64_t)INT32_MAX ||
        requested_octets > (uint64_t)octetstring_capacity(&decoded_storage->fileData[0])) {
        return AVIC_BACNET_FILE_DECODE_TRANSFER_TOO_LARGE;
    }

    request->operation = AVIC_BACNET_FILE_READ;
    request->object_type = (uint16_t)decoded_storage->object_type;
    request->object_instance = decoded_storage->object_instance;
    request->start_position = decoded_storage->type.stream.fileStartPosition;
    request->requested_octet_count = (uint32_t)requested_octets;
    return AVIC_BACNET_FILE_DECODE_OK;
}

avic_bacnet_file_decode_status_t avic_bacnet_decode_atomic_write_file(
    const uint8_t *service_request,
    uint16_t service_len,
    BACNET_ATOMIC_WRITE_FILE_DATA *decoded_storage,
    avic_bacnet_file_request_t *request)
{
    const BACNET_OCTET_STRING *file_data;

    if (!service_request || service_len == 0 || !decoded_storage || !request) {
        return AVIC_BACNET_FILE_DECODE_INVALID_ARGUMENT;
    }
    memset(decoded_storage, 0, sizeof(*decoded_storage));
    clear_request(request);

    if (awf_decode_service_request(
            service_request, (unsigned)service_len, decoded_storage) < 0) {
        return AVIC_BACNET_FILE_DECODE_INVALID_ENCODING;
    }
    if (decoded_storage->object_type != OBJECT_FILE) {
        return AVIC_BACNET_FILE_DECODE_INCONSISTENT_OBJECT_TYPE;
    }
    if (decoded_storage->access != FILE_STREAM_ACCESS) {
        return AVIC_BACNET_FILE_DECODE_ACCESS_METHOD_MISMATCH;
    }
    /* Niagara FileHandler rejects every negative position, including -1.
     * The lower-level descriptor helper's append sentinel is not reachable
     * through the AtomicWriteFile server handler. */
    if (decoded_storage->type.stream.fileStartPosition < 0) {
        return AVIC_BACNET_FILE_DECODE_INVALID_START_POSITION;
    }

    file_data = &decoded_storage->fileData[0];
    request->file_data_length = octetstring_length(file_data);
    request->file_data = octetstring_value_const(file_data);
    if (request->file_data_length > (size_t)INT32_MAX ||
        (request->file_data_length > 0u && !request->file_data)) {
        clear_request(request);
        return AVIC_BACNET_FILE_DECODE_TRANSFER_TOO_LARGE;
    }

    request->operation = AVIC_BACNET_FILE_WRITE;
    request->object_type = (uint16_t)decoded_storage->object_type;
    request->object_instance = decoded_storage->object_instance;
    request->start_position = decoded_storage->type.stream.fileStartPosition;
    request->requested_octet_count = (uint32_t)request->file_data_length;
    return AVIC_BACNET_FILE_DECODE_OK;
}

/*
 * Encode server ACKs only from Rust-approved response values. The local
 * scratch APDU bounds the upstream BACnet Stack codec, which has no capacity
 * parameter. Reserve conservative protocol overhead before accepting payload.
 */
avic_bacnet_file_encode_status_t avic_bacnet_encode_atomic_read_file_ack(
    uint8_t *apdu,
    size_t apdu_capacity,
    uint8_t invoke_id,
    const avic_bacnet_file_read_ack_t *ack,
    size_t *encoded_length)
{
    BACNET_ATOMIC_READ_FILE_DATA data;
    uint8_t encoded[MAX_NPDU];
    int length;

    if (!apdu || !ack || !encoded_length ||
        (ack->file_data_length > 0u && !ack->file_data)) {
        return AVIC_BACNET_FILE_ENCODE_INVALID_ARGUMENT;
    }
    *encoded_length = 0u;
    if (ack->start_position > (uint32_t)INT32_MAX) {
        return AVIC_BACNET_FILE_ENCODE_INVALID_POSITION;
    }
    memset(&data, 0, sizeof(data));
    if (ack->file_data_length > (size_t)octetstring_capacity(&data.fileData[0]) ||
        ack->file_data_length > (size_t)MAX_NPDU - 32u) {
        return AVIC_BACNET_FILE_ENCODE_TRANSFER_TOO_LARGE;
    }
    data.access = FILE_STREAM_ACCESS;
    data.type.stream.fileStartPosition = (int32_t)ack->start_position;
    data.type.stream.requestedOctetCount =
        (BACNET_UNSIGNED_INTEGER)ack->file_data_length;
    data.endOfFile = ack->end_of_file != 0;
    if (!octetstring_init(
            &data.fileData[0], ack->file_data, ack->file_data_length)) {
        return AVIC_BACNET_FILE_ENCODE_TRANSFER_TOO_LARGE;
    }

    length = arf_ack_encode_apdu(encoded, invoke_id, &data);
    if (length <= 0 || (size_t)length > sizeof(encoded)) {
        return AVIC_BACNET_FILE_ENCODE_FAILED;
    }
    if ((size_t)length > apdu_capacity) {
        return AVIC_BACNET_FILE_ENCODE_BUFFER_TOO_SMALL;
    }
    memcpy(apdu, encoded, (size_t)length);
    *encoded_length = (size_t)length;
    return AVIC_BACNET_FILE_ENCODE_OK;
}

avic_bacnet_file_encode_status_t avic_bacnet_encode_atomic_write_file_ack(
    uint8_t *apdu,
    size_t apdu_capacity,
    uint8_t invoke_id,
    const avic_bacnet_file_write_ack_t *ack,
    size_t *encoded_length)
{
    BACNET_ATOMIC_WRITE_FILE_DATA data;
    uint8_t encoded[MAX_NPDU];
    int length;

    if (!apdu || !ack || !encoded_length) {
        return AVIC_BACNET_FILE_ENCODE_INVALID_ARGUMENT;
    }
    *encoded_length = 0u;
    if (ack->start_position > (uint32_t)INT32_MAX) {
        return AVIC_BACNET_FILE_ENCODE_INVALID_POSITION;
    }

    memset(&data, 0, sizeof(data));
    data.access = FILE_STREAM_ACCESS;
    data.type.stream.fileStartPosition = (int32_t)ack->start_position;

    length = awf_ack_encode_apdu(encoded, invoke_id, &data);
    if (length <= 0 || (size_t)length > sizeof(encoded)) {
        return AVIC_BACNET_FILE_ENCODE_FAILED;
    }
    if ((size_t)length > apdu_capacity) {
        return AVIC_BACNET_FILE_ENCODE_BUFFER_TOO_SMALL;
    }
    memcpy(apdu, encoded, (size_t)length);
    *encoded_length = (size_t)length;
    return AVIC_BACNET_FILE_ENCODE_OK;
}
