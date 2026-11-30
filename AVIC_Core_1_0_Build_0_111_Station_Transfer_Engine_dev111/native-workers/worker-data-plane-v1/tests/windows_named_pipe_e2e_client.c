#define _WIN32_WINNT 0x0601
#define WIN32_LEAN_AND_MEAN
#include "avic_worker_uds_client.h"
#include "avic_worker_data_v1.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    static const uint8_t payload[] =
        "{\"schema_version\":1,\"items\":[{\"point_id\":\"ahu.supply_temp\","
        "\"value\":22.25,\"quality\":\"GOOD\",\"sequence\":1}]}";
    avic_worker_frame_fields fields = {
        AVIC_WORKER_TELEMETRY_BATCH, 0, "bacnet-a", 1, 1, 77
    };
    uint8_t frame[AVIC_WORKER_HEADER_SIZE + sizeof(payload) - 1u];
    size_t frame_length = 0;
    avic_worker_uds_config config;
    avic_worker_uds_status status;
    uint16_t nack_code = 0;
    char command[16];

    if (argc != 4) return 2;
    printf("READY\n");
    fflush(stdout);
    if (!fgets(command, sizeof(command), stdin) || strcmp(command, "go\n") != 0)
        return 3;
    if (avic_worker_frame_encode(frame, sizeof(frame), &fields, payload,
                                 sizeof(payload) - 1u, &frame_length)
        != AVIC_WORKER_FRAME_OK)
        return 4;

    memset(&config, 0, sizeof(config));
    config.socket_path = argv[1];
    config.connect_timeout_ms = 3000;
    config.io_timeout_ms = 3000;
    config.expected_server_pid = (DWORD)strtoul(argv[2], NULL, 10);
    config.expected_server_sid = argv[3];
    status = avic_worker_uds_send_telemetry(&config, frame, frame_length, &nack_code);
    printf("%d %u\n", (int)status, (unsigned)nack_code);
    fflush(stdout);
    return status == AVIC_WORKER_UDS_OK ? 0 : 1;
}
