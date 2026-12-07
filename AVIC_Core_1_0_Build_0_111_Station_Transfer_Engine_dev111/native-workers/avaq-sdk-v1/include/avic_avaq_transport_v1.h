#ifndef AVIC_AVAQ_TRANSPORT_V1_H
#define AVIC_AVAQ_TRANSPORT_V1_H

#include "avic_avaq_v1.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct avic_avaq_client avic_avaq_client;

typedef struct avic_avaq_client_config {
    const char *endpoint;             /* absolute UDS path or \\\\.\\pipe\\avic-avaq-<worker-id> */
    uint32_t expected_server_pid;
    uint64_t expected_server_start_token; /* kernel process creation/start token */
    uint32_t expected_server_uid;     /* Linux */
    uint32_t expected_server_gid;     /* Linux */
    const char *expected_server_sid;  /* Windows */
    uint32_t connect_timeout_ms;      /* 1..60000 */
    uint32_t io_timeout_ms;           /* 1..60000 */
} avic_avaq_client_config;

/* Connect once and authenticate the kernel-reported server identity.
 * The connection is persistent; callers must close and re-establish it after
 * any I/O error or session replacement. No automatic retry/replay is done. */
avic_avaq_status avic_avaq_client_connect(
    const avic_avaq_client_config *config, avic_avaq_client **client_out);
avic_avaq_status avic_avaq_client_send(
    avic_avaq_client *client, const uint8_t *frame, size_t frame_length);
avic_avaq_status avic_avaq_client_receive(
    avic_avaq_client *client, uint8_t *frame_buffer,
    size_t frame_capacity, avic_avaq_frame_view *view);
void avic_avaq_client_close(avic_avaq_client *client);

#ifdef __cplusplus
}
#endif
#endif
