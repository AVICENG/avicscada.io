#ifndef AVIC_MSTP_IPC_FRAMING_H
#define AVIC_MSTP_IPC_FRAMING_H

#include <stddef.h>
#include <stdint.h>

#define AVIC_MSTP_IPC_MAX_FRAME_BYTES (1024u * 1024u)

typedef enum avic_mstp_ipc_framing_status {
    AVIC_MSTP_IPC_FRAMING_OK = 0,
    AVIC_MSTP_IPC_FRAMING_INVALID_ARGUMENT,
    AVIC_MSTP_IPC_FRAMING_INVALID_LENGTH,
    AVIC_MSTP_IPC_FRAMING_INVALID_JSON,
    AVIC_MSTP_IPC_FRAMING_TRUNCATED,
    AVIC_MSTP_IPC_FRAMING_CALLBACK_FAILED,
    AVIC_MSTP_IPC_FRAMING_NO_MEMORY,
    AVIC_MSTP_IPC_FRAMING_POISONED
} avic_mstp_ipc_framing_status;

typedef int (*avic_mstp_ipc_frame_callback)(
    const uint8_t *json_body, size_t body_length, void *context);

typedef struct avic_mstp_ipc_framer {
    uint8_t header[4];
    size_t header_used;
    uint8_t *body;
    size_t body_length;
    size_t body_used;
    int poisoned;
} avic_mstp_ipc_framer;

void avic_mstp_ipc_framer_init(avic_mstp_ipc_framer *framer);
void avic_mstp_ipc_framer_destroy(avic_mstp_ipc_framer *framer);

/*
 * Feed arbitrary stream fragments. Handles partial headers/bodies and multiple
 * frames in one input chunk. Each body is validated as a JSON object before
 * the synchronous callback. Any framing, JSON or callback error poisons the
 * framer; the transport must be closed rather than resynchronized.
 */
avic_mstp_ipc_framing_status avic_mstp_ipc_framer_feed(
    avic_mstp_ipc_framer *framer, const uint8_t *bytes, size_t length,
    avic_mstp_ipc_frame_callback on_frame, void *context);

/* Call exactly once at transport EOF; only a frame boundary is clean EOF. */
avic_mstp_ipc_framing_status avic_mstp_ipc_framer_finish(
    avic_mstp_ipc_framer *framer);

/* Encode one JSON body as 4-byte unsigned big-endian length + body. */
avic_mstp_ipc_framing_status avic_mstp_ipc_frame_encode(
    const uint8_t *json_body, size_t body_length,
    uint8_t **frame_bytes, size_t *frame_length);

#endif
