#ifndef AVIC_MSTP_IPC_STOP_H
#define AVIC_MSTP_IPC_STOP_H

#include <jansson.h>
#include <stdint.h>

typedef struct avic_mstp_ipc_scope {
    char installation_id[129];
    char project_id[129];
    char station_id[129];
    char driver_instance_id[129];
    char worker_id[37];
} avic_mstp_ipc_scope;

typedef struct avic_mstp_ipc_context {
    avic_mstp_ipc_scope scope;
    uint64_t generation;
    uint64_t incoming_sequence;
    uint64_t outgoing_sequence;
    int initialized;
    int stopping;
    char correlation_id[37];
    char lifecycle_attempt_id[37];
} avic_mstp_ipc_context;

typedef enum avic_mstp_ipc_status {
    AVIC_MSTP_IPC_OK = 0,
    AVIC_MSTP_IPC_INVALID_ARGUMENT,
    AVIC_MSTP_IPC_INVALID_ENVELOPE,
    AVIC_MSTP_IPC_SCOPE_MISMATCH,
    AVIC_MSTP_IPC_GENERATION_MISMATCH,
    AVIC_MSTP_IPC_SEQUENCE_REJECTED,
    AVIC_MSTP_IPC_INVALID_STOP_PAYLOAD,
    AVIC_MSTP_IPC_INVALID_STATE,
    AVIC_MSTP_IPC_IDENTITY_REJECTED,
    AVIC_MSTP_IPC_SERIALIZATION_FAILED
} avic_mstp_ipc_status;

/* Bind immutable launch identity from the first initialize envelope (sequence 1). */
avic_mstp_ipc_status avic_mstp_ipc_accept_initialize(
    avic_mstp_ipc_context *context, json_t *envelope);

/* Validate STOP v1 against immutable scope, generation, sequence and exact payload. */
avic_mstp_ipc_status avic_mstp_ipc_accept_stop(
    avic_mstp_ipc_context *context, json_t *envelope);

/* Build one strict correlated stop_ack. Caller owns the returned json_t reference. */
json_t *avic_mstp_ipc_build_stop_ack(avic_mstp_ipc_context *context,
                                     const char *sent_at_utc);

int avic_mstp_ipc_uuid_valid(const char *value);

#endif
