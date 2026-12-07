#include "avic_avaq_v1.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

typedef struct memory_io { uint8_t bytes[AVIC_AVAQ_MAX_FRAME]; size_t length; } memory_io;
static int mem_read(void *ctx, uint8_t *dst, size_t n) {
    memory_io *m = (memory_io *)ctx;
    if (m->length < n) return 0;
    memcpy(dst, m->bytes, n);
    memmove(m->bytes, m->bytes + n, m->length - n);
    m->length -= n;
    return 1;
}
static int mem_write(void *ctx, const uint8_t *src, size_t n) {
    memory_io *m = (memory_io *)ctx;
    if (n > sizeof(m->bytes) - m->length) return 0;
    memcpy(m->bytes + m->length, src, n);
    m->length += n;
    return 1;
}
int main(void) {
    static const uint8_t payload[] = "{\"task_id\":\"task-1\"}";
    uint8_t frame[AVIC_AVAQ_MAX_FRAME];
    size_t written = 0;
    avic_avaq_frame_view view;
    assert(avic_avaq_encode(frame, sizeof(frame), AVIC_AVAQ_READ_REQUEST,
        7, 19, payload, sizeof(payload)-1, &written) == AVIC_AVAQ_OK);
    assert(written == AVIC_AVAQ_HEADER_SIZE + sizeof(payload)-1);
    assert(frame[0] == 0x41 && frame[1] == 0x56 && frame[2] == 0x41 && frame[3] == 0x51);
    assert(avic_avaq_decode(frame, written, &view) == AVIC_AVAQ_OK);
    assert(view.kind == AVIC_AVAQ_READ_REQUEST && view.sequence == 7 && view.correlation_id == 19);
    assert(view.payload_length == sizeof(payload)-1);
    assert(memcmp(view.payload, payload, sizeof(payload)-1) == 0);

    memory_io io = {{0},0};
    assert(avic_avaq_write_frame(mem_write, &io, frame, written) == AVIC_AVAQ_OK);
    uint8_t read_buffer[AVIC_AVAQ_MAX_FRAME];
    assert(avic_avaq_read_frame(mem_read, &io, read_buffer, sizeof(read_buffer), &view) == AVIC_AVAQ_OK);
    assert(view.sequence == 7 && view.correlation_id == 19);

    assert(avic_avaq_encode(frame, sizeof(frame), AVIC_AVAQ_READ_REQUEST,
        0, 19, payload, sizeof(payload)-1, &written) == AVIC_AVAQ_ZERO_SEQUENCE);
    assert(avic_avaq_encode(frame, sizeof(frame), AVIC_AVAQ_READ_REQUEST,
        1, 0, payload, sizeof(payload)-1, &written) == AVIC_AVAQ_ZERO_CORRELATION);
    assert(avic_avaq_encode(frame, 8, AVIC_AVAQ_READ_REQUEST,
        1, 1, payload, sizeof(payload)-1, &written) == AVIC_AVAQ_BUFFER_TOO_SMALL);

    frame[0] = 0;
    assert(avic_avaq_decode(frame, AVIC_AVAQ_HEADER_SIZE, &view) == AVIC_AVAQ_BAD_MAGIC);
    puts("AVIC AVAQ v1 codec tests passed");
    return 0;
}
