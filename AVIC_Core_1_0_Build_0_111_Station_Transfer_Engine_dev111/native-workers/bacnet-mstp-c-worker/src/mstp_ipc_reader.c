#include "mstp_ipc_reader.h"

#include <string.h>

#ifdef _WIN32
#include <stdint.h>

enum { IPC_READ_CHUNK = 4096u };
static int enqueue_frame(const uint8_t *body, size_t length, void *context)
{
    avic_mstp_ipc_reader *reader = (avic_mstp_ipc_reader *)context;
    return avic_mstp_ipc_queue_push(reader->queue, body, length) ? 0 : -1;
}

static DWORD WINAPI reader_thread_main(LPVOID context)
{
    avic_mstp_ipc_reader *reader = (avic_mstp_ipc_reader *)context;
    uint8_t buffer[IPC_READ_CHUNK];
    for (;;) {
        DWORD received = 0u;
        BOOL ok = ReadFile(reader->input_handle, buffer,
                           (DWORD)sizeof(buffer), &received, NULL);
        if (!ok) {
            DWORD error = GetLastError();
            if (error == ERROR_BROKEN_PIPE || error == ERROR_HANDLE_EOF) {
                avic_mstp_ipc_framing_status finish =
                    avic_mstp_ipc_framer_finish(&reader->framer);
                avic_mstp_ipc_queue_close(reader->queue,
                    finish == AVIC_MSTP_IPC_FRAMING_OK ? 0 : 1001);
            } else {
                avic_mstp_ipc_queue_close(reader->queue,
                    error == 0u ? 1002 : (int)error);
            }
            return 0u;
        }
        if (received == 0u) {
            avic_mstp_ipc_framing_status finish =
                avic_mstp_ipc_framer_finish(&reader->framer);
            avic_mstp_ipc_queue_close(reader->queue,
                finish == AVIC_MSTP_IPC_FRAMING_OK ? 0 : 1001);
            return 0u;
        }
        {
            avic_mstp_ipc_framing_status status =
                avic_mstp_ipc_framer_feed(&reader->framer, buffer,
                    (size_t)received, enqueue_frame, reader);
            if (status != AVIC_MSTP_IPC_FRAMING_OK) {
                avic_mstp_ipc_queue_close(reader->queue, 1003);
                return 0u;
            }
        }
    }
}

int avic_mstp_ipc_reader_start(avic_mstp_ipc_reader *reader,
                               avic_mstp_ipc_queue *queue,
                               HANDLE input_handle)
{
    if (reader == NULL || queue == NULL || input_handle == NULL ||
        input_handle == INVALID_HANDLE_VALUE) return 0;
    memset(reader, 0, sizeof(*reader));
    reader->queue = queue;
    reader->input_handle = input_handle;
    avic_mstp_ipc_framer_init(&reader->framer);
    reader->thread = CreateThread(NULL, 0u, reader_thread_main, reader, 0u, NULL);
    if (reader->thread == NULL) {
        avic_mstp_ipc_framer_destroy(&reader->framer);
        return 0;
    }
    reader->started = 1;
    return 1;
}

int avic_mstp_ipc_reader_join(avic_mstp_ipc_reader *reader)
{
    DWORD result;
    if (reader == NULL || !reader->started || reader->thread == NULL) return 0;
    result = WaitForSingleObject(reader->thread, INFINITE);
    if (result != WAIT_OBJECT_0) return 0;
    CloseHandle(reader->thread);
    reader->thread = NULL;
    reader->started = 0;
    return 1;
}

void avic_mstp_ipc_reader_destroy(avic_mstp_ipc_reader *reader)
{
    if (reader == NULL) return;
    if (reader->started) (void)avic_mstp_ipc_reader_join(reader);
    avic_mstp_ipc_framer_destroy(&reader->framer);
    memset(reader, 0, sizeof(*reader));
}
#else
int avic_mstp_ipc_reader_start(avic_mstp_ipc_reader *reader,
                               avic_mstp_ipc_queue *queue,
                               int input_handle)
{
    (void)reader;
    (void)queue;
    (void)input_handle;
    return 0;
}
int avic_mstp_ipc_reader_join(avic_mstp_ipc_reader *reader)
{
    (void)reader;
    return 0;
}
void avic_mstp_ipc_reader_destroy(avic_mstp_ipc_reader *reader)
{
    if (reader != NULL) memset(reader, 0, sizeof(*reader));
}
#endif
