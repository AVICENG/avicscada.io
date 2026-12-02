#define _GNU_SOURCE
#include "avic_worker_uds_client.h"
#include "avic_worker_data_v1.h"
#include "avic_worker_payload_v1.h"

#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    printf("%ld\n", (long)getpid());
    fflush(stdout);

    char command[8];
    if (!fgets(command, sizeof(command), stdin) || strcmp(command, "go\n") != 0)
        return 3;

    const avic_worker_telemetry_item item = {
        .point_id = "ahu.supply_temp",
        .value_type = AVIC_WORKER_VALUE_F64,
        .quality = AVIC_WORKER_QUALITY_GOOD,
        .sequence = 1,
        .source_timestamp_ns = 0,
        .status_flags = 0,
        .value.real_value = 22.25
    };
    uint8_t payload[512];
    size_t payload_length = 0;
    if (avic_worker_telemetry_batch_encode(&item, 1, payload, sizeof(payload),
        &payload_length) != AVIC_WORKER_PAYLOAD_OK)
        return 4;

    avic_worker_frame_fields fields = {
        AVIC_WORKER_TELEMETRY_BATCH, 0, "bacnet-a", 1, 1, 77
    };
    uint8_t frame[AVIC_WORKER_HEADER_SIZE + sizeof(payload)];
    size_t frame_length = 0;
    if (avic_worker_frame_encode(frame, sizeof(frame), &fields, payload,
                                 payload_length, &frame_length)
        != AVIC_WORKER_FRAME_OK)
        return 5;

    avic_worker_uds_config config = {
        argv[1], 1000, 2000, getppid(), geteuid(), getegid()
    };
    uint16_t nack_code = 0;
    avic_worker_uds_status status =
        avic_worker_uds_send_telemetry(&config, frame, frame_length, &nack_code);
    printf("%d %u\n", (int)status, (unsigned)nack_code);
    fflush(stdout);
    return status == AVIC_WORKER_UDS_OK ? 0 : 1;
}
