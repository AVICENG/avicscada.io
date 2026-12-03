#define _GNU_SOURCE
#define _DEFAULT_SOURCE
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_event_loop.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
int main(void)
{
    avic_mstp_event_loop loop;
    avic_mstp_serial serial = {0};
    assert(avic_mstp_event_loop_init(&loop, &serial, 5u, 127u, 4u,
        35u, 20u, 100u, NULL, NULL) == AVIC_MSTP_LOOP_INVALID_ARGUMENT);
    puts("BACnet MS/TP event loop fail-closed test passed");
    return 0;
}
#else
#include <errno.h>
#include <fcntl.h>
#include <pty.h>
#include <time.h>
#include <unistd.h>

static void pause_ms(long milliseconds)
{
    struct timespec delay;
    delay.tv_sec = milliseconds / 1000;
    delay.tv_nsec = (milliseconds % 1000) * 1000000L;
    while (nanosleep(&delay, &delay) != 0 && errno == EINTR) {}
}

static size_t encode_frame(uint8_t *wire, avic_mstp_frame_type type,
                           uint8_t destination, uint8_t source)
{
    avic_mstp_frame frame = {type, destination, source, 0u, NULL};
    size_t length = 0u;
    assert(avic_mstp_frame_encode(&frame, wire, AVIC_MSTP_MAX_FRAME_LENGTH,
                                 &length) == AVIC_MSTP_FRAME_OK);
    return length;
}

typedef struct frame_capture {
    unsigned count;
    avic_mstp_fsm_action action;
} frame_capture;

static void on_frame(const avic_mstp_frame *frame,
                     const avic_mstp_fsm_output *output, void *context)
{
    frame_capture *capture = (frame_capture *)context;
    assert(frame != NULL);
    ++capture->count;
    capture->action = output->action;
}

int main(void)
{
    avic_mstp_serial serial;
    avic_mstp_event_loop loop;
    frame_capture capture = {0u, AVIC_MSTP_FSM_ACTION_NONE};
    int master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC | O_NONBLOCK);
    int slave;
    char *slave_name;
    uint8_t incoming[AVIC_MSTP_MAX_FRAME_LENGTH];
    uint8_t outgoing[AVIC_MSTP_MAX_FRAME_LENGTH];
    uint8_t payload[AVIC_MSTP_MAX_DATA_LENGTH];
    size_t incoming_length;
    ssize_t outgoing_length;
    avic_mstp_frame decoded;

    assert(master >= 0);
    assert(grantpt(master) == 0);
    assert(unlockpt(master) == 0);
    slave_name = ptsname(master);
    assert(slave_name != NULL);
    slave = openat(AT_FDCWD, slave_name, O_RDWR | O_NOCTTY | O_CLOEXEC);
    assert(slave >= 0);
    assert(dup2(slave, 198) == 198);
    assert(setenv("AVIC_WORKER_SERIAL_FD", "198", 1) == 0);
    assert(avic_mstp_serial_open(&serial, 38400, "none"));
    assert(avic_mstp_event_loop_init(&loop, &serial, 5u, 127u, 4u,
        35u, 10u, 100u, on_frame, &capture) == AVIC_MSTP_LOOP_OK);

    /* A valid PFM must cross RX parser -> MAC FSM -> automatic TX response. */
    incoming_length = encode_frame(incoming, AVIC_MSTP_FRAME_POLL_FOR_MASTER,
                                   5u, 9u);
    assert(write(master, incoming, incoming_length) == (ssize_t)incoming_length);
    assert(avic_mstp_event_loop_step(&loop, 30u) == AVIC_MSTP_LOOP_OK);
    assert(capture.count == 1u);
    assert(capture.action == AVIC_MSTP_FSM_ACTION_SEND_REPLY_TO_POLL);
    outgoing_length = read(master, outgoing, sizeof(outgoing));
    assert(outgoing_length > 0);
    assert(avic_mstp_frame_decode(outgoing, (size_t)outgoing_length,
        &decoded, payload, sizeof(payload)) == AVIC_MSTP_FRAME_OK);
    assert(decoded.type == AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER);
    assert(decoded.source == 5u && decoded.destination == 9u);

    /* Token reception advances the MAC; an empty queue triggers PFM discovery. */
    incoming_length = encode_frame(incoming, AVIC_MSTP_FRAME_TOKEN, 5u, 9u);
    assert(write(master, incoming, incoming_length) == (ssize_t)incoming_length);
    assert(avic_mstp_event_loop_step(&loop, 20u) == AVIC_MSTP_LOOP_OK);
    assert(loop.bridge.fsm.state == AVIC_MSTP_MAC_DONE_WITH_TOKEN);
    assert(avic_mstp_event_loop_step(&loop, 5u) == AVIC_MSTP_LOOP_IDLE);
    outgoing_length = read(master, outgoing, sizeof(outgoing));
    assert(outgoing_length > 0);
    assert(avic_mstp_frame_decode(outgoing, (size_t)outgoing_length,
        &decoded, payload, sizeof(payload)) == AVIC_MSTP_FRAME_OK);
    assert(decoded.type == AVIC_MSTP_FRAME_POLL_FOR_MASTER);
    assert(decoded.source == 5u && decoded.destination == 6u);

    /* The matching Reply-To-Poll automatically causes token handoff. */
    incoming_length = encode_frame(incoming,
        AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER, 5u, 6u);
    assert(write(master, incoming, incoming_length) == (ssize_t)incoming_length);
    assert(avic_mstp_event_loop_step(&loop, 20u) == AVIC_MSTP_LOOP_OK);
    outgoing_length = read(master, outgoing, sizeof(outgoing));
    assert(outgoing_length > 0);
    assert(avic_mstp_frame_decode(outgoing, (size_t)outgoing_length,
        &decoded, payload, sizeof(payload)) == AVIC_MSTP_FRAME_OK);
    assert(decoded.type == AVIC_MSTP_FRAME_TOKEN);
    assert(decoded.source == 5u && decoded.destination == 6u);
    assert(loop.bridge.fsm.state == AVIC_MSTP_MAC_PASS_TOKEN);
    assert(capture.count == 3u);
    assert(capture.action == AVIC_MSTP_FSM_ACTION_SEND_TOKEN);

    /* An inter-octet gap aborts an incomplete candidate; it is never dispatched. */
    incoming_length = encode_frame(incoming, AVIC_MSTP_FRAME_TOKEN, 5u, 9u);
    assert(write(master, incoming, 4u) == 4);
    (void)avic_mstp_event_loop_step(&loop, 5u);
    assert(loop.bridge.parser.state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST);
    pause_ms(15);
    (void)avic_mstp_event_loop_step(&loop, 1u);
    assert(loop.bridge.parser.state == AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST);
    assert(loop.bridge.parser.malformed_frames > 0u);
    assert(capture.count == 3u);

    avic_mstp_event_loop_request_stop(&loop);
    assert(avic_mstp_event_loop_step(&loop, 1u) == AVIC_MSTP_LOOP_STOPPED);
    avic_mstp_event_loop_finish(&loop);

    /*
     * External-mux contract: caller supplies RX bytes directly; this API
     * must not perform another serial read or wait. STOP then blocks all
     * further RX/timer work before the caller closes its Worker handle.
     */
    assert(avic_mstp_event_loop_init(&loop, &serial, 5u, 127u, 4u,
        35u, 10u, 100u, on_frame, &capture) == AVIC_MSTP_LOOP_OK);
    incoming_length = encode_frame(incoming,
        AVIC_MSTP_FRAME_POLL_FOR_MASTER, 5u, 9u);
    assert(avic_mstp_event_loop_on_serial_rx(
        &loop, incoming, incoming_length, 1000u) == AVIC_MSTP_LOOP_OK);
    assert(capture.count == 4u);
    assert(avic_mstp_event_loop_next_deadline_ms(&loop) == 1500u);
    assert(avic_mstp_event_loop_on_timer_tick(&loop, 1499u) ==
           AVIC_MSTP_LOOP_OK);
    assert(loop.bridge.fsm.state == AVIC_MSTP_MAC_IDLE);
    assert(avic_mstp_event_loop_on_timer_tick(&loop, 1500u) ==
           AVIC_MSTP_LOOP_OK);
    assert(loop.bridge.fsm.state == AVIC_MSTP_MAC_NO_TOKEN);
    assert(avic_mstp_event_loop_next_deadline_ms(&loop) == 1550u);
    outgoing_length = read(master, outgoing, sizeof(outgoing));
    assert(outgoing_length > 0);
    assert(avic_mstp_frame_decode(outgoing, (size_t)outgoing_length,
        &decoded, payload, sizeof(payload)) == AVIC_MSTP_FRAME_OK);
    assert(decoded.type == AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER);
    avic_mstp_event_loop_request_stop(&loop);
    assert(avic_mstp_event_loop_on_serial_rx(
        &loop, incoming, incoming_length, 1001u) == AVIC_MSTP_LOOP_STOPPED);
    assert(avic_mstp_event_loop_on_timer_tick(
        &loop, 1001u) == AVIC_MSTP_LOOP_STOPPED);
    avic_mstp_event_loop_finish(&loop);

    avic_mstp_serial_close(&serial);
    assert(fcntl(198, F_GETFD) >= 0); /* Supervisor retains descriptor ownership. */
    close(198);
    close(slave);
    close(master);
    puts("BACnet MS/TP RX-FSM-TX PTY event-loop tests passed");
    return 0;
}
#endif
