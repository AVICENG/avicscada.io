#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_ipc_reader.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
int main(void)
{
    static const char json[] = "{\"kind\":\"hello\"}";
    uint8_t frame[4u + sizeof(json) - 1u];
    DWORD written = 0u;
    HANDLE read_pipe = NULL, write_pipe = NULL;
    avic_mstp_ipc_queue queue;
    avic_mstp_ipc_reader reader;
    uint8_t *body = NULL;
    size_t length = 0u;
    const size_t body_length = sizeof(json) - 1u;
    frame[0] = 0u; frame[1] = 0u;
    frame[2] = 0u; frame[3] = (uint8_t)body_length;
    memcpy(frame + 4u, json, body_length);
    assert(CreatePipe(&read_pipe, &write_pipe, NULL, 0u));
    assert(avic_mstp_ipc_queue_init(&queue));
    assert(avic_mstp_ipc_reader_start(&reader, &queue, read_pipe));
    assert(WriteFile(write_pipe, frame, (DWORD)sizeof(frame), &written, NULL));
    assert(written == (DWORD)sizeof(frame));
    CloseHandle(write_pipe);
    assert(avic_mstp_ipc_reader_join(&reader));
    assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == 1);
    assert(length == body_length && memcmp(body, json, length) == 0);
    free(body);
    assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == -1);
    assert(avic_mstp_ipc_queue_get_close_status(&queue) == 0);
    avic_mstp_ipc_reader_destroy(&reader);
    avic_mstp_ipc_queue_destroy(&queue);
    CloseHandle(read_pipe);
    puts("BACnet MS/TP Windows IPC reader EOF test passed");
    return 0;
}
#else
int main(void)
{
    avic_mstp_ipc_reader reader;
    avic_mstp_ipc_queue queue;
    assert(avic_mstp_ipc_queue_init(&queue));
    assert(!avic_mstp_ipc_reader_start(&reader, &queue, 0));
    avic_mstp_ipc_reader_destroy(&reader);
    avic_mstp_ipc_queue_destroy(&queue);
    puts("BACnet MS/TP IPC reader platform guard test passed");
    return 0;
}
#endif
