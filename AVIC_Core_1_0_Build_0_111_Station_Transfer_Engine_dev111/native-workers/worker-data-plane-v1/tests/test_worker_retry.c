#include "avic_worker_uds_client.h"

#include <stdio.h>
#include <string.h>

static int failures;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

typedef struct fake_sender {
    const avic_worker_uds_status *statuses;
    const uint16_t *nack_codes;
    size_t status_count;
    size_t calls;
    const uint8_t *expected_frame;
    size_t expected_length;
    int exact_frame_preserved;
} fake_sender;

static avic_worker_uds_status fake_send(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    uint16_t *nack_code,
    void *opaque) {
    fake_sender *sender = (fake_sender *)opaque;
    (void)config;
    if (frame != sender->expected_frame || frame_length != sender->expected_length
        || memcmp(frame, sender->expected_frame, frame_length) != 0)
        sender->exact_frame_preserved = 0;
    size_t index = sender->calls++;
    if (index >= sender->status_count) return AVIC_WORKER_UDS_IO_ERROR;
    *nack_code = sender->nack_codes ? sender->nack_codes[index] : 0;
    return sender->statuses[index];
}

static avic_worker_uds_status run(fake_sender *sender,
                                  const avic_worker_retry_policy *policy,
                                  uint16_t *nack_code) {
    avic_worker_uds_config config;
    memset(&config, 0, sizeof(config));
    config.connect_timeout_ms = 1000;
    config.io_timeout_ms = 1000;
    return avic_worker_send_telemetry_with_retry(
        fake_send, sender, &config, sender->expected_frame,
        sender->expected_length, policy, nack_code);
}

int main(void) {
    uint8_t frame[108] = {0};
    const avic_worker_retry_policy policy = { 3, 1, 2, 100 };
    uint16_t nack = 0;

    {
        const avic_worker_uds_status statuses[] = {
            AVIC_WORKER_UDS_IO_TIMEOUT,
            AVIC_WORKER_UDS_CONNECT_ERROR,
            AVIC_WORKER_UDS_OK
        };
        fake_sender sender = { statuses, NULL, 3, 0, frame, sizeof(frame), 1 };
        CHECK(run(&sender, &policy, &nack) == AVIC_WORKER_UDS_OK);
        CHECK(sender.calls == 3);
        CHECK(sender.exact_frame_preserved);
    }
    {
        const avic_worker_uds_status statuses[] = {
            AVIC_WORKER_UDS_NACK, AVIC_WORKER_UDS_OK
        };
        const uint16_t codes[] = { 1, 0 };
        fake_sender sender = { statuses, codes, 2, 0, frame, sizeof(frame), 1 };
        CHECK(run(&sender, &policy, &nack) == AVIC_WORKER_UDS_OK);
        CHECK(sender.calls == 2);
        CHECK(sender.exact_frame_preserved);
    }
    {
        const avic_worker_uds_status statuses[] = { AVIC_WORKER_UDS_NACK, AVIC_WORKER_UDS_OK };
        const uint16_t codes[] = { 2, 0 };
        fake_sender sender = { statuses, codes, 2, 0, frame, sizeof(frame), 1 };
        CHECK(run(&sender, &policy, &nack) == AVIC_WORKER_UDS_NACK);
        CHECK(nack == 2);
        CHECK(sender.calls == 1);
    }
    {
        const avic_worker_uds_status statuses[] = {
            AVIC_WORKER_UDS_PEER_IDENTITY_MISMATCH, AVIC_WORKER_UDS_OK
        };
        fake_sender sender = { statuses, NULL, 2, 0, frame, sizeof(frame), 1 };
        CHECK(run(&sender, &policy, &nack) == AVIC_WORKER_UDS_PEER_IDENTITY_MISMATCH);
        CHECK(sender.calls == 1);
    }
    {
        const avic_worker_uds_status statuses[] = {
            AVIC_WORKER_UDS_IO_TIMEOUT, AVIC_WORKER_UDS_IO_TIMEOUT,
            AVIC_WORKER_UDS_OK
        };
        fake_sender sender = { statuses, NULL, 3, 0, frame, sizeof(frame), 1 };
        const avic_worker_retry_policy limited = { 2, 1, 2, 100 };
        CHECK(run(&sender, &limited, &nack) == AVIC_WORKER_UDS_IO_TIMEOUT);
        CHECK(sender.calls == 2);
    }
    {
        const avic_worker_uds_status statuses[] = { AVIC_WORKER_UDS_OK };
        fake_sender sender = { statuses, NULL, 1, 0, frame, sizeof(frame), 1 };
        const avic_worker_retry_policy invalid = { 0, 1, 2, 100 };
        CHECK(run(&sender, &invalid, &nack) == AVIC_WORKER_UDS_INVALID_ARGUMENT);
        CHECK(sender.calls == 0);
    }

    if (failures) {
        fprintf(stderr, "%d retry test(s) failed\n", failures);
        return 1;
    }
    return 0;
}
