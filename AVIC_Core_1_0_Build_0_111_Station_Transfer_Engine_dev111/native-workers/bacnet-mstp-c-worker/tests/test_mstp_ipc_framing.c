#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_ipc_framing.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct capture {
    unsigned count;
    char last[128];
    int fail;
} capture;

static int on_frame(const uint8_t *body, size_t length, void *opaque)
{
    capture *result = (capture *)opaque;
    assert(length < sizeof(result->last));
    memcpy(result->last, body, length);
    result->last[length] = '\0';
    result->count++;
    return result->fail ? -1 : 0;
}

static void test_fragmented_header_and_body(void)
{
    const uint8_t frame[] = {0, 0, 0, 13,
        '{','"','o','k','"',':','t','r','u','e','}'};
    avic_mstp_ipc_framer framer;
    capture result = {0};
    size_t i;
    avic_mstp_ipc_framer_init(&framer);
    for (i = 0; i < sizeof(frame); ++i) {
        assert(avic_mstp_ipc_framer_feed(&framer, &frame[i], 1,
                                         on_frame, &result) ==
               AVIC_MSTP_IPC_FRAMING_OK);
    }
    assert(result.count == 1);
    assert(strcmp(result.last, "{\"ok\":true}") == 0);
    assert(avic_mstp_ipc_framer_finish(&framer) == AVIC_MSTP_IPC_FRAMING_OK);
    avic_mstp_ipc_framer_destroy(&framer);
}

static void test_multiple_frames_in_one_chunk_and_encode(void)
{
    const uint8_t a[] = "{\"n\":1}";
    const uint8_t b[] = "{\"n\":2}";
    uint8_t *fa = NULL, *fb = NULL, *joined;
    size_t la = 0, lb = 0;
    avic_mstp_ipc_framer framer;
    capture result = {0};
    assert(avic_mstp_ipc_frame_encode(a, sizeof(a) - 1, &fa, &la) ==
           AVIC_MSTP_IPC_FRAMING_OK);
    assert(avic_mstp_ipc_frame_encode(b, sizeof(b) - 1, &fb, &lb) ==
           AVIC_MSTP_IPC_FRAMING_OK);
    joined = (uint8_t *)malloc(la + lb);
    assert(joined != NULL);
    memcpy(joined, fa, la);
    memcpy(joined + la, fb, lb);
    avic_mstp_ipc_framer_init(&framer);
    assert(avic_mstp_ipc_framer_feed(&framer, joined, la + lb,
                                     on_frame, &result) ==
           AVIC_MSTP_IPC_FRAMING_OK);
    assert(result.count == 2);
    assert(strcmp(result.last, "{\"n\":2}") == 0);
    assert(avic_mstp_ipc_framer_finish(&framer) == AVIC_MSTP_IPC_FRAMING_OK);
    avic_mstp_ipc_framer_destroy(&framer);
    free(joined);
    free(fa);
    free(fb);
}

static void test_rejects_bad_lengths_before_allocation(void)
{
    const uint8_t zero[] = {0, 0, 0, 0};
    const uint8_t too_big[] = {0, 0x10, 0, 1};
    avic_mstp_ipc_framer framer;
    capture result = {0};
    avic_mstp_ipc_framer_init(&framer);
    assert(avic_mstp_ipc_framer_feed(&framer, zero, sizeof(zero),
                                     on_frame, &result) ==
           AVIC_MSTP_IPC_FRAMING_INVALID_LENGTH);
    assert(avic_mstp_ipc_framer_feed(&framer, zero, sizeof(zero),
                                     on_frame, &result) ==
           AVIC_MSTP_IPC_FRAMING_POISONED);
    avic_mstp_ipc_framer_destroy(&framer);
    avic_mstp_ipc_framer_init(&framer);
    assert(avic_mstp_ipc_framer_feed(&framer, too_big, sizeof(too_big),
                                     on_frame, &result) ==
           AVIC_MSTP_IPC_FRAMING_INVALID_LENGTH);
    avic_mstp_ipc_framer_destroy(&framer);
}

static void test_eof_requires_frame_boundary(void)
{
    const uint8_t partial_header[] = {0, 0};
    const uint8_t partial_body[] = {0, 0, 0, 5, '{','}'};
    avic_mstp_ipc_framer framer;
    capture result = {0};
    avic_mstp_ipc_framer_init(&framer);
    assert(avic_mstp_ipc_framer_feed(&framer, partial_header,
                                     sizeof(partial_header), on_frame,
                                     &result) == AVIC_MSTP_IPC_FRAMING_OK);
    assert(avic_mstp_ipc_framer_finish(&framer) ==
           AVIC_MSTP_IPC_FRAMING_TRUNCATED);
    avic_mstp_ipc_framer_destroy(&framer);
    avic_mstp_ipc_framer_init(&framer);
    assert(avic_mstp_ipc_framer_feed(&framer, partial_body,
                                     sizeof(partial_body), on_frame,
                                     &result) == AVIC_MSTP_IPC_FRAMING_OK);
    assert(avic_mstp_ipc_framer_finish(&framer) ==
           AVIC_MSTP_IPC_FRAMING_TRUNCATED);
    avic_mstp_ipc_framer_destroy(&framer);
}

static void test_rejects_invalid_json_and_callback_failure(void)
{
    const uint8_t bad[] = {0, 0, 0, 1, 'x'};
    const uint8_t good[] = {0, 0, 0, 2, '{','}'};
    avic_mstp_ipc_framer framer;
    capture result = {0};
    avic_mstp_ipc_framer_init(&framer);
    assert(avic_mstp_ipc_framer_feed(&framer, bad, sizeof(bad),
                                     on_frame, &result) ==
           AVIC_MSTP_IPC_FRAMING_INVALID_JSON);
    avic_mstp_ipc_framer_destroy(&framer);
    avic_mstp_ipc_framer_init(&framer);
    result.fail = 1;
    assert(avic_mstp_ipc_framer_feed(&framer, good, sizeof(good),
                                     on_frame, &result) ==
           AVIC_MSTP_IPC_FRAMING_CALLBACK_FAILED);
    avic_mstp_ipc_framer_destroy(&framer);
}

int main(void)
{
    test_fragmented_header_and_body();
    test_multiple_frames_in_one_chunk_and_encode();
    test_rejects_bad_lengths_before_allocation();
    test_eof_requires_frame_boundary();
    test_rejects_invalid_json_and_callback_failure();
    puts("BACnet MS/TP bounded IPC framing tests passed");
    return 0;
}
