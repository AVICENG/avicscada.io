#ifndef AVIC_MSTP_EVENT_LOOP_H
#define AVIC_MSTP_EVENT_LOOP_H

#include "mstp_rx_fsm_bridge.h"
#include "mstp_runtime.h"

#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

typedef enum avic_mstp_event_loop_status {
    AVIC_MSTP_LOOP_OK = 0,
    AVIC_MSTP_LOOP_IDLE,
    AVIC_MSTP_LOOP_STOPPED,
    AVIC_MSTP_LOOP_INVALID_ARGUMENT,
    AVIC_MSTP_LOOP_CLOCK_FAILED,
    AVIC_MSTP_LOOP_SERIAL_FAILED,
    AVIC_MSTP_LOOP_FSM_FAILED,
    AVIC_MSTP_LOOP_TX_FAILED,
    AVIC_MSTP_LOOP_APPLICATION_PAYLOAD_REQUIRED
} avic_mstp_event_loop_status;

typedef void (*avic_mstp_loop_frame_callback)(
    const avic_mstp_frame *frame,
    const avic_mstp_fsm_output *transition,
    void *context);

typedef struct avic_mstp_event_loop {
    avic_mstp_serial *serial;
    avic_mstp_rx_fsm_bridge bridge;
    avic_mstp_loop_frame_callback on_frame;
    void *callback_context;
    uint64_t last_bus_activity_ms;
    uint64_t last_rx_byte_ms;
    uint64_t state_entered_ms;
    uint64_t current_event_time_ms;
    uint32_t inter_octet_timeout_ms;
    uint32_t tx_timeout_ms;
    uint16_t event_count;
    bool initialized;
    bool stop_requested;
    bool stopped;
    avic_mstp_event_loop_status last_status;
} avic_mstp_event_loop;

/*
 * Initializes the MAC/RX parser over an already-adopted Supervisor serial
 * handle. The loop never opens or closes the OS descriptor/handle.
 */
avic_mstp_event_loop_status avic_mstp_event_loop_init(
    avic_mstp_event_loop *loop,
    avic_mstp_serial *serial,
    uint16_t station_address,
    uint16_t max_master,
    uint16_t max_info_frames,
    uint16_t usage_timeout_ms,
    uint32_t inter_octet_timeout_ms,
    uint32_t tx_timeout_ms,
    avic_mstp_loop_frame_callback on_frame,
    void *callback_context);

/*
 * External-multiplexer API. These calls never read from or wait on the serial
 * endpoint. The caller must service IPC (including STOP) before invoking RX.
 * now_ms is monotonic milliseconds from the same clock used by event_mux.
 */
avic_mstp_event_loop_status avic_mstp_event_loop_on_serial_rx(
    avic_mstp_event_loop *loop, const uint8_t *bytes, size_t length,
    uint64_t now_ms);
avic_mstp_event_loop_status avic_mstp_event_loop_on_timer_tick(
    avic_mstp_event_loop *loop, uint64_t now_ms);
uint64_t avic_mstp_event_loop_next_deadline_ms(
    const avic_mstp_event_loop *loop);

/*
 * Performs one bounded legacy iteration: serial RX, partial-frame timeout handling,
 * decoded-frame -> FSM transitions, due MAC timer transition, and control
 * frame TX. wait_ms bounds the serial wait; use a small quantum (1..10 ms).
 * Payload-bearing actions deliberately fail closed until the BACnet
 * application callback/NPDU service is connected.
 */
avic_mstp_event_loop_status avic_mstp_event_loop_step(
    avic_mstp_event_loop *loop, uint32_t wait_ms);

/* Cooperative STOP request; caller must stop stepping and let Rust ACK/reap. */
void avic_mstp_event_loop_request_stop(avic_mstp_event_loop *loop);

/* Resets parser state and detaches the non-owning serial reference. */
void avic_mstp_event_loop_finish(avic_mstp_event_loop *loop);

#endif
