#include "avic_worker_data_v1.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures = 0;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

static size_t read_hex_fixture(uint8_t *out, size_t capacity) {
    FILE *file = fopen("tests/golden_vector.hex", "rb");
    if (!file) return 0;
    size_t count = 0;
    int high = -1;
    int ch;
    while ((ch = fgetc(file)) != EOF) {
        if (ch == ' ' || ch == '\n' || ch == '\r' || ch == '\t') continue;
        int value;
        if (ch >= '0' && ch <= '9') value = ch - '0';
        else if (ch >= 'a' && ch <= 'f') value = ch - 'a' + 10;
        else if (ch >= 'A' && ch <= 'F') value = ch - 'A' + 10;
        else { fclose(file); return 0; }
        if (high < 0) high = value;
        else {
            if (count >= capacity) { fclose(file); return 0; }
            out[count++] = (uint8_t)((high << 4) | value);
            high = -1;
        }
    }
    fclose(file);
    return high < 0 ? count : 0;
}

static void test_shared_golden_vector(void) {
    uint8_t expected[AVIC_WORKER_HEADER_SIZE + 2];
    size_t expected_length = read_hex_fixture(expected, sizeof(expected));
    CHECK(expected_length == sizeof(expected));

    const uint8_t payload[] = { 0x7b, 0x7d };
    avic_worker_frame_fields fields = {
        AVIC_WORKER_TELEMETRY_BATCH, 0, "bacnet01", 7, 42, 99
    };
    uint8_t encoded[sizeof(expected)];
    size_t written = 0;
    CHECK(avic_worker_frame_encode(encoded, sizeof(encoded), &fields,
                                   payload, sizeof(payload), &written)
          == AVIC_WORKER_FRAME_OK);
    CHECK(written == sizeof(expected));
    CHECK(memcmp(encoded, expected, sizeof(expected)) == 0);

    avic_worker_frame_view view;
    CHECK(avic_worker_frame_decode(expected, expected_length, &view)
          == AVIC_WORKER_FRAME_OK);
    CHECK(view.message_kind == AVIC_WORKER_TELEMETRY_BATCH);
    CHECK(view.flags == 0);
    CHECK(strcmp(view.worker_id, "bacnet01") == 0);
    CHECK(view.station_generation == 7);
    CHECK(view.sequence == 42);
    CHECK(view.correlation_id == 99);
    CHECK(view.payload_length == 2);
    CHECK(memcmp(view.payload, payload, sizeof(payload)) == 0);
}

static void test_encode_rejects_invalid_inputs(void) {
    uint8_t output[AVIC_WORKER_HEADER_SIZE + 16];
    size_t written = 123;
    avic_worker_frame_fields fields = {
        AVIC_WORKER_TELEMETRY_BATCH, 0, "bacnet01", 7, 1, 9
    };
    CHECK(avic_worker_frame_encode(output, 1, &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_BUFFER_TOO_SMALL);
    CHECK(written == 0);
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 1, &written)
          == AVIC_WORKER_FRAME_INVALID_ARGUMENT);
    fields.worker_id = "bad worker";
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_INVALID_WORKER_ID);
    fields.worker_id = "bacnet01";
    fields.station_generation = 0;
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_INVALID_GENERATION);
    fields.station_generation = 7;
    fields.sequence = 0;
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_INVALID_SEQUENCE);
    fields.sequence = 1;
    fields.correlation_id = 0;
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_INVALID_MESSAGE_SHAPE);
    fields.correlation_id = 9;
    fields.flags = 1;
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_UNSUPPORTED_FLAGS);
    fields.flags = 0;
    fields.message_kind = 99;
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_UNKNOWN_KIND);
    fields.message_kind = 4; /* reserved process-heartbeat kind */
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, NULL, 0, &written)
          == AVIC_WORKER_FRAME_UNKNOWN_KIND);
    fields.message_kind = AVIC_WORKER_READY;
    const uint8_t one_byte = 0x01;
    CHECK(avic_worker_frame_encode(output, sizeof(output), &fields, &one_byte, 1, &written)
          == AVIC_WORKER_FRAME_INVALID_MESSAGE_SHAPE);
}

static void test_decode_rejects_malformed_frames(void) {
    uint8_t frame[AVIC_WORKER_HEADER_SIZE + 2];
    size_t length = read_hex_fixture(frame, sizeof(frame));
    avic_worker_frame_view view;
    CHECK(length == sizeof(frame));

    frame[0] ^= 0xff;
    CHECK(avic_worker_frame_decode(frame, length, &view) == AVIC_WORKER_FRAME_BAD_MAGIC);
    frame[0] ^= 0xff;

    frame[5] = 2;
    CHECK(avic_worker_frame_decode(frame, length, &view) == AVIC_WORKER_FRAME_UNSUPPORTED_MAJOR);
    frame[5] = 1;

    frame[7] = 1;
    CHECK(avic_worker_frame_decode(frame, length, &view) == AVIC_WORKER_FRAME_UNSUPPORTED_MINOR);
    frame[7] = 0;

    frame[11] = 99;
    CHECK(avic_worker_frame_decode(frame, length, &view) == AVIC_WORKER_FRAME_UNKNOWN_KIND);
    frame[11] = AVIC_WORKER_TELEMETRY_BATCH;

    frame[9] = 109;
    CHECK(avic_worker_frame_decode(frame, length, &view) == AVIC_WORKER_FRAME_INVALID_HEADER_SIZE);
    frame[9] = 108;

    frame[15] = 1;
    CHECK(avic_worker_frame_decode(frame, length, &view) == AVIC_WORKER_FRAME_UNSUPPORTED_FLAGS);
    frame[15] = 0;

    frame[16] = 0;
    frame[17] = 16;
    frame[18] = 0;
    frame[19] = 1;
    CHECK(avic_worker_frame_decode(frame, length, &view) == AVIC_WORKER_FRAME_PAYLOAD_TOO_LARGE);

    CHECK(avic_worker_frame_decode(frame, AVIC_WORKER_HEADER_SIZE - 1u, &view)
          == AVIC_WORKER_FRAME_TRUNCATED_HEADER);

    length = read_hex_fixture(frame, sizeof(frame));
    CHECK(avic_worker_frame_decode(frame, length - 1u, &view)
          == AVIC_WORKER_FRAME_LENGTH_MISMATCH);

    length = read_hex_fixture(frame, sizeof(frame));
    frame[29] = 'X';
    CHECK(avic_worker_frame_decode(frame, length, &view)
          == AVIC_WORKER_FRAME_INVALID_WORKER_ID);

    length = read_hex_fixture(frame, sizeof(frame));
    frame[20] = '@';
    CHECK(avic_worker_frame_decode(frame, length, &view)
          == AVIC_WORKER_FRAME_INVALID_WORKER_ID);

    length = read_hex_fixture(frame, sizeof(frame));
    memset(frame + 84, 0, 8);
    CHECK(avic_worker_frame_decode(frame, length, &view)
          == AVIC_WORKER_FRAME_INVALID_GENERATION);

    length = read_hex_fixture(frame, sizeof(frame));
    memset(frame + 92, 0, 8);
    CHECK(avic_worker_frame_decode(frame, length, &view)
          == AVIC_WORKER_FRAME_INVALID_SEQUENCE);

    length = read_hex_fixture(frame, sizeof(frame));
    memset(frame + 100, 0, 8);
    CHECK(avic_worker_frame_decode(frame, length, &view)
          == AVIC_WORKER_FRAME_INVALID_MESSAGE_SHAPE);

    length = read_hex_fixture(frame, sizeof(frame));
    frame[11] = 4; /* reserved process-heartbeat kind */
    CHECK(avic_worker_frame_decode(frame, length, &view)
          == AVIC_WORKER_FRAME_UNKNOWN_KIND);
}

static void test_bacnet_server_rpc_frame_kinds(void) {
    const uint8_t payload[] = { '{', '}' };
    uint8_t frame[AVIC_WORKER_HEADER_SIZE + sizeof(payload)];
    size_t written = 0;
    avic_worker_frame_view view;
    avic_worker_frame_fields fields = {
        AVIC_WORKER_BACNET_SERVER_REQUEST, 0, "bacnet01", 7, 1, 901
    };
    CHECK(avic_worker_frame_encode(frame, sizeof(frame), &fields,
                                   payload, sizeof(payload), &written)
          == AVIC_WORKER_FRAME_OK);
    CHECK(avic_worker_frame_decode(frame, written, &view) == AVIC_WORKER_FRAME_OK);
    CHECK(view.message_kind == AVIC_WORKER_BACNET_SERVER_REQUEST);
    CHECK(view.correlation_id == 901);

    fields.message_kind = AVIC_WORKER_BACNET_SERVER_RESPONSE;
    CHECK(avic_worker_frame_encode(frame, sizeof(frame), &fields,
                                   payload, sizeof(payload), &written)
          == AVIC_WORKER_FRAME_OK);
    CHECK(avic_worker_frame_decode(frame, written, &view) == AVIC_WORKER_FRAME_OK);
    CHECK(view.message_kind == AVIC_WORKER_BACNET_SERVER_RESPONSE);

    fields.message_kind = AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST;
    fields.sequence = 2;
    fields.correlation_id = 902;
    CHECK(avic_worker_frame_encode(frame, sizeof(frame), &fields,
                                   payload, sizeof(payload), &written)
          == AVIC_WORKER_FRAME_OK);
    CHECK(avic_worker_frame_decode(frame, written, &view) == AVIC_WORKER_FRAME_OK);
    CHECK(view.message_kind == AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST);

    fields.message_kind = AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE;
    CHECK(avic_worker_frame_encode(frame, sizeof(frame), &fields,
                                   payload, sizeof(payload), &written)
          == AVIC_WORKER_FRAME_OK);
    CHECK(avic_worker_frame_decode(frame, written, &view) == AVIC_WORKER_FRAME_OK);
    CHECK(view.message_kind == AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE);
}
 
static void test_maximum_payload_and_empty_control_frame(void) {
    uint8_t *payload = (uint8_t *)calloc(AVIC_WORKER_MAX_PAYLOAD_BYTES, 1);
    uint8_t *frame = (uint8_t *)malloc(AVIC_WORKER_MAX_FRAME_BYTES);
    CHECK(payload != NULL && frame != NULL);
    if (!payload || !frame) { free(payload); free(frame); return; }

    avic_worker_frame_fields fields = {
        AVIC_WORKER_TELEMETRY_BATCH, 0, "modbus01", 3, 1, 7
    };
    size_t written = 0;
    CHECK(avic_worker_frame_encode(frame, AVIC_WORKER_MAX_FRAME_BYTES, &fields,
                                   payload, AVIC_WORKER_MAX_PAYLOAD_BYTES, &written)
          == AVIC_WORKER_FRAME_OK);
    CHECK(written == AVIC_WORKER_MAX_FRAME_BYTES);
    avic_worker_frame_view view;
    CHECK(avic_worker_frame_decode(frame, written, &view) == AVIC_WORKER_FRAME_OK);
    CHECK(view.payload_length == AVIC_WORKER_MAX_PAYLOAD_BYTES);

    fields.message_kind = AVIC_WORKER_READY;
    fields.sequence = 2;
    CHECK(avic_worker_frame_encode(frame, AVIC_WORKER_MAX_FRAME_BYTES, &fields,
                                   NULL, 0, &written) == AVIC_WORKER_FRAME_OK);
    CHECK(avic_worker_frame_decode(frame, written, &view) == AVIC_WORKER_FRAME_OK);
    CHECK(view.payload_length == 0);
    free(payload);
    free(frame);
}

int main(void) {
    test_shared_golden_vector();
    test_encode_rejects_invalid_inputs();
    test_decode_rejects_malformed_frames();
    test_maximum_payload_and_empty_control_frame();
    test_bacnet_server_rpc_frame_kinds();
    if (failures) {
        fprintf(stderr, "Worker Data Plane v1 tests failed: %d\n", failures);
        return 1;
    }
    puts("Worker Data Plane v1 tests passed");
    return 0;
}
