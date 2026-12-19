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
    request->operation = AVIC_BACNET_FILE_WRITE;
    request->object_type = (uint16_t)decoded_storage->object_type;
    request->object_instance = decoded_storage->object_instance;
    request->start_position = decoded_storage->type.stream.fileStartPosition;
    request->file_data = octetstring_value_const(file_data);
    request->file_data_length = octetstring_length(file_data);
    request->requested_octet_count = (uint32_t)request->file_data_length;
    return AVIC_BACNET_FILE_DECODE_OK;
}
