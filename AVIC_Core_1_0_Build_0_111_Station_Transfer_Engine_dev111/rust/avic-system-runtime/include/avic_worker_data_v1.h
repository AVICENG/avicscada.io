#ifndef AVIC_WORKER_DATA_V1_H
#define AVIC_WORKER_DATA_V1_H

/* Compatibility include: the standalone C SDK is the authoritative header. */
#include "../../../native-workers/worker-data-plane-v1/include/avic_worker_data_v1.h"

#pragma pack(push, 1)
struct avic_worker_frame_v1 {
    uint8_t magic_be[4];
    uint8_t protocol_major_be[2];
    uint8_t protocol_minor_be[2];
    uint8_t header_size_be[2];
    uint8_t message_kind_be[2];
    uint8_t flags_be[4];
    uint8_t payload_length_be[4];
    char worker_id[AVIC_WORKER_ID_CAPACITY];
    uint8_t station_generation_be[8];
    uint8_t sequence_be[8];
    uint8_t correlation_id_be[8];
};
#pragma pack(pop)

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(struct avic_worker_frame_v1) == AVIC_WORKER_HEADER_SIZE,
               "AVIC Worker Data Plane v1 header size mismatch");
#endif

#endif
