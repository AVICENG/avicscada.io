#include "avic_worker_payload_v1.h"

#include <assert.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static void test_single_f64_golden_payload(void) {
    const avic_worker_telemetry_item item = {
        .point_id = "ahu.supply_temp",
        .value_type = AVIC_WORKER_VALUE_F64,
        .quality = AVIC_WORKER_QUALITY_GOOD,
        .sequence = 1,
        .source_timestamp_ns = UINT64_C(1700000000000000000),
        .status_flags = 0,
        .value.real_value = 21.5
    };
    uint8_t output[512];
    size_t written = 0;
    assert(avic_worker_telemetry_batch_encode(&item, 1, output, sizeof(output), &written)
        == AVIC_WORKER_PAYLOAD_OK);
    assert(written == AVIC_WORKER_TELEMETRY_HEADER_SIZE
        + AVIC_WORKER_TELEMETRY_ITEM_HEADER_SIZE + strlen(item.point_id) + 8u);
    assert(memcmp(output, "AVTP", 4) == 0);
    assert(output[4] == 0 && output[5] == 1);
    assert(output[6] == 0 && output[7] == 1);
    assert(output[8] == 0 && output[9] == strlen(item.point_id));
    assert(output[10] == AVIC_WORKER_VALUE_F64);
    assert(output[11] == AVIC_WORKER_QUALITY_GOOD);
    assert(output[12] == 0 && output[13] == 0);
    assert(memcmp(output + AVIC_WORKER_TELEMETRY_HEADER_SIZE
        + AVIC_WORKER_TELEMETRY_ITEM_HEADER_SIZE, item.point_id, strlen(item.point_id)) == 0);
}

static void test_all_scalar_types_and_utf8(void) {
    static const uint8_t text[] = {0xd0, 0x9f, 0xd1, 0x80, 0xd0, 0xb8, 0xd0, 0xb2, 0xd0, 0xb5, 0xd1, 0x82};
    const avic_worker_telemetry_item items[] = {
        {.point_id="p.null", .value_type=AVIC_WORKER_VALUE_NULL, .quality=AVIC_WORKER_QUALITY_BAD, .sequence=1},
        {.point_id="p.bool", .value_type=AVIC_WORKER_VALUE_BOOL, .quality=AVIC_WORKER_QUALITY_GOOD, .sequence=2, .value.boolean_value=1},
        {.point_id="p.i64", .value_type=AVIC_WORKER_VALUE_I64, .quality=AVIC_WORKER_QUALITY_UNCERTAIN, .sequence=3, .value.signed_value=-42},
        {.point_id="p.u64", .value_type=AVIC_WORKER_VALUE_U64, .quality=AVIC_WORKER_QUALITY_GOOD, .sequence=4, .value.unsigned_value=UINT64_C(18446744073709551600)},
        {.point_id="p.f64", .value_type=AVIC_WORKER_VALUE_F64, .quality=AVIC_WORKER_QUALITY_GOOD, .sequence=5, .value.real_value=0.125},
        {.point_id="p.text", .value_type=AVIC_WORKER_VALUE_UTF8, .quality=AVIC_WORKER_QUALITY_COMM_LOST, .sequence=6, .value.text_value={text, sizeof(text)}}
    };
    uint8_t output[4096];
    size_t written = 0;
    assert(avic_worker_telemetry_batch_encode(items, sizeof(items)/sizeof(items[0]),
        output, sizeof(output), &written) == AVIC_WORKER_PAYLOAD_OK);
    assert(written > AVIC_WORKER_TELEMETRY_HEADER_SIZE);
    assert(output[6] == 0 && output[7] == 6);
}

static void test_invalid_inputs_fail_before_write(void) {
    uint8_t output[64];
    size_t written = 99;
    avic_worker_telemetry_item item = {
        .point_id="p", .value_type=AVIC_WORKER_VALUE_F64,
        .quality=AVIC_WORKER_QUALITY_GOOD, .sequence=1,
        .value.real_value=NAN
    };
    memset(output, 0xa5, sizeof(output));
    assert(avic_worker_telemetry_batch_encode(&item, 1, output, sizeof(output), &written)
        == AVIC_WORKER_PAYLOAD_INVALID_VALUE);
    assert(written == 0);
    for (size_t i=0;i<sizeof(output);++i) assert(output[i] == 0xa5);

    item.value_type = AVIC_WORKER_VALUE_BOOL;
    item.value.boolean_value = 2;
    assert(avic_worker_telemetry_batch_encode(&item, 1, output, sizeof(output), &written)
        == AVIC_WORKER_PAYLOAD_INVALID_VALUE);

    item.value_type = AVIC_WORKER_VALUE_NULL;
    item.quality = 99;
    assert(avic_worker_telemetry_batch_encode(&item, 1, output, sizeof(output), &written)
        == AVIC_WORKER_PAYLOAD_INVALID_QUALITY);

    item.quality = AVIC_WORKER_QUALITY_GOOD;
    item.sequence = 0;
    assert(avic_worker_telemetry_batch_encode(&item, 1, output, sizeof(output), &written)
        == AVIC_WORKER_PAYLOAD_INVALID_SEQUENCE);

    item.sequence = 1;
    item.value_type = AVIC_WORKER_VALUE_UTF8;
    item.value.text_value.bytes = (const uint8_t *)"\xff";
    item.value.text_value.length = 1;
    assert(avic_worker_telemetry_batch_encode(&item, 1, output, sizeof(output), &written)
        == AVIC_WORKER_PAYLOAD_INVALID_UTF8);

    item.value_type = AVIC_WORKER_VALUE_NULL;
    assert(avic_worker_telemetry_batch_encode(&item, 1, output, 1, &written)
        == AVIC_WORKER_PAYLOAD_BUFFER_TOO_SMALL);
    assert(avic_worker_telemetry_batch_encode(&item, 0, output, sizeof(output), &written)
        == AVIC_WORKER_PAYLOAD_INVALID_ITEM_COUNT);
}

int main(void) {
    test_single_f64_golden_payload();
    test_all_scalar_types_and_utf8();
    test_invalid_inputs_fail_before_write();
    puts("AVIC Worker binary telemetry payload v1 tests passed");
    return 0;
}
