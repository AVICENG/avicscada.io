#include "mstp_ipc_framing.h"

#include <jansson.h>
#include <stdlib.h>
#include <string.h>

static void reset_frame(avic_mstp_ipc_framer *framer)
{
    free(framer->body);
    framer->body = NULL;
    framer->body_length = 0;
    framer->body_used = 0;
    framer->header_used = 0;
}

void avic_mstp_ipc_framer_init(avic_mstp_ipc_framer *framer)
{
    if (framer != NULL) {
        memset(framer, 0, sizeof(*framer));
    }
}

void avic_mstp_ipc_framer_destroy(avic_mstp_ipc_framer *framer)
{
    if (framer != NULL) {
        reset_frame(framer);
        framer->poisoned = 1;
    }
}

static avic_mstp_ipc_framing_status poison(
    avic_mstp_ipc_framer *framer, avic_mstp_ipc_framing_status status)
{
    reset_frame(framer);
    framer->poisoned = 1;
    return status;
}

static avic_mstp_ipc_framing_status validate_json_object(
    const uint8_t *body, size_t length)
{
    json_error_t error;
    json_t *value = json_loadb((const char *)body, length,
                               JSON_REJECT_DUPLICATES, &error);
    if (value == NULL) {
        return AVIC_MSTP_IPC_FRAMING_INVALID_JSON;
    }
    if (!json_is_object(value)) {
        json_decref(value);
        return AVIC_MSTP_IPC_FRAMING_INVALID_JSON;
    }
    json_decref(value);
    return AVIC_MSTP_IPC_FRAMING_OK;
}

avic_mstp_ipc_framing_status avic_mstp_ipc_framer_feed(
    avic_mstp_ipc_framer *framer, const uint8_t *bytes, size_t length,
    avic_mstp_ipc_frame_callback on_frame, void *context)
{
    size_t offset = 0;
    if (framer == NULL || (bytes == NULL && length != 0) || on_frame == NULL) {
        return AVIC_MSTP_IPC_FRAMING_INVALID_ARGUMENT;
    }
    if (framer->poisoned) {
        return AVIC_MSTP_IPC_FRAMING_POISONED;
    }

    while (offset < length) {
        if (framer->header_used < sizeof(framer->header)) {
            size_t needed = sizeof(framer->header) - framer->header_used;
            size_t available = length - offset;
            size_t take = needed < available ? needed : available;
            memcpy(framer->header + framer->header_used, bytes + offset, take);
            framer->header_used += take;
            offset += take;
            if (framer->header_used < sizeof(framer->header)) {
                continue;
            }

            framer->body_length =
                ((size_t)framer->header[0] << 24) |
                ((size_t)framer->header[1] << 16) |
                ((size_t)framer->header[2] << 8) |
                (size_t)framer->header[3];
            if (framer->body_length == 0 ||
                framer->body_length > AVIC_MSTP_IPC_MAX_FRAME_BYTES) {
                return poison(framer, AVIC_MSTP_IPC_FRAMING_INVALID_LENGTH);
            }
            framer->body = (uint8_t *)malloc(framer->body_length);
            if (framer->body == NULL) {
                return poison(framer, AVIC_MSTP_IPC_FRAMING_NO_MEMORY);
            }
        }

        if (framer->body_used < framer->body_length) {
            size_t needed = framer->body_length - framer->body_used;
            size_t available = length - offset;
            size_t take = needed < available ? needed : available;
            memcpy(framer->body + framer->body_used, bytes + offset, take);
            framer->body_used += take;
            offset += take;
        }

        if (framer->body_used == framer->body_length) {
            avic_mstp_ipc_framing_status valid =
                validate_json_object(framer->body, framer->body_length);
            if (valid != AVIC_MSTP_IPC_FRAMING_OK) {
                return poison(framer, valid);
            }
            if (on_frame(framer->body, framer->body_length, context) != 0) {
                return poison(framer, AVIC_MSTP_IPC_FRAMING_CALLBACK_FAILED);
            }
            reset_frame(framer);
        }
    }
    return AVIC_MSTP_IPC_FRAMING_OK;
}

avic_mstp_ipc_framing_status avic_mstp_ipc_framer_finish(
    avic_mstp_ipc_framer *framer)
{
    if (framer == NULL) {
        return AVIC_MSTP_IPC_FRAMING_INVALID_ARGUMENT;
    }
    if (framer->poisoned) {
        return AVIC_MSTP_IPC_FRAMING_POISONED;
    }
    if (framer->header_used != 0 || framer->body != NULL ||
        framer->body_used != 0) {
        return poison(framer, AVIC_MSTP_IPC_FRAMING_TRUNCATED);
    }
    return AVIC_MSTP_IPC_FRAMING_OK;
}

avic_mstp_ipc_framing_status avic_mstp_ipc_frame_encode(
    const uint8_t *json_body, size_t body_length,
    uint8_t **frame_bytes, size_t *frame_length)
{
    json_error_t error;
    json_t *value;
    uint8_t *frame;
    if (json_body == NULL || frame_bytes == NULL || frame_length == NULL) {
        return AVIC_MSTP_IPC_FRAMING_INVALID_ARGUMENT;
    }
    *frame_bytes = NULL;
    *frame_length = 0;
    if (body_length == 0 || body_length > AVIC_MSTP_IPC_MAX_FRAME_BYTES) {
        return AVIC_MSTP_IPC_FRAMING_INVALID_LENGTH;
    }
    value = json_loadb((const char *)json_body, body_length,
                       JSON_REJECT_DUPLICATES, &error);
    if (value == NULL || !json_is_object(value)) {
        if (value != NULL) {
            json_decref(value);
        }
        return AVIC_MSTP_IPC_FRAMING_INVALID_JSON;
    }
    json_decref(value);

    frame = (uint8_t *)malloc(body_length + 4);
    if (frame == NULL) {
        return AVIC_MSTP_IPC_FRAMING_NO_MEMORY;
    }
    frame[0] = (uint8_t)((body_length >> 24) & 0xffu);
    frame[1] = (uint8_t)((body_length >> 16) & 0xffu);
    frame[2] = (uint8_t)((body_length >> 8) & 0xffu);
    frame[3] = (uint8_t)(body_length & 0xffu);
    memcpy(frame + 4, json_body, body_length);
    *frame_bytes = frame;
    *frame_length = body_length + 4;
    return AVIC_MSTP_IPC_FRAMING_OK;
}
