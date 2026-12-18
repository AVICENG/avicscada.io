#include "mstp_fsm.h"
#include <stddef.h>
#include <string.h>

static uint8_t next_address(const avic_mstp_fsm *f)
{
    return (uint8_t)(((uint16_t)f->timing.station_address + 1u) %
                     ((uint16_t)f->timing.max_master + 1u));
}
static uint8_t after_address(const avic_mstp_fsm *f, uint8_t address)
{
    return (uint8_t)(((uint16_t)address + 1u) %
                     ((uint16_t)f->timing.max_master + 1u));
}
static void move(avic_mstp_fsm *f, avic_mstp_fsm_output *o,
                 avic_mstp_mac_state state, avic_mstp_fsm_action action)
{
    f->state = state;
    o->action = action;
}
static bool addressed_here(const avic_mstp_fsm *f,
                           const avic_mstp_fsm_input *i)
{
    return i->destination_address == f->timing.station_address;
}
static bool addressed_here_or_broadcast(const avic_mstp_fsm *f,
                                        const avic_mstp_fsm_input *i)
{
    return addressed_here(f, i) || i->destination_address == 255u;
}
static bool valid_frame_type(avic_mstp_fsm_frame_type type)
{
    switch (type) {
    case AVIC_MSTP_FSM_TOKEN:
    case AVIC_MSTP_FSM_POLL_FOR_MASTER:
    case AVIC_MSTP_FSM_REPLY_TO_POLL:
    case AVIC_MSTP_FSM_TEST_REQUEST:
    case AVIC_MSTP_FSM_TEST_RESPONSE:
    case AVIC_MSTP_FSM_DATA_EXPECTING_REPLY:
    case AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY:
    case AVIC_MSTP_FSM_REPLY_POSTPONED:
        return true;
    default:
        return false;
    }
}

static bool no_reply_type(avic_mstp_fsm_frame_type t)
{
    return t == AVIC_MSTP_FSM_TEST_RESPONSE ||
           t == AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
}
static bool request_type(avic_mstp_fsm_frame_type t)
{
    return t == AVIC_MSTP_FSM_TEST_REQUEST ||
           t == AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
}

avic_mstp_mac_status avic_mstp_fsm_init(
    avic_mstp_fsm *fsm, uint16_t station_address, uint16_t max_master,
    uint16_t max_info_frames, uint16_t usage_timeout_ms)
{
    avic_mstp_mac_status s;
    if (fsm == NULL) return AVIC_MSTP_MAC_INVALID_ARGUMENT;
    memset(fsm, 0, sizeof(*fsm));
    s = avic_mstp_mac_timing_init(&fsm->timing, station_address, max_master,
                                  max_info_frames, usage_timeout_ms);
    if (s != AVIC_MSTP_MAC_OK) return s;
    fsm->state = AVIC_MSTP_MAC_INITIALIZE;
    return AVIC_MSTP_MAC_OK;
}

bool avic_mstp_fsm_step(
    avic_mstp_fsm *f, const avic_mstp_fsm_input *i,
    avic_mstp_fsm_output *o)
{
    if (f == NULL || i == NULL || o == NULL ||
        (unsigned)f->state >= (unsigned)AVIC_MSTP_MAC_STATE_COUNT)
        return false;

    /* Reject contradictory or impossible decoded-frame metadata before any
       state mutation. The parser must pass only a single validated frame. */
    if (i->received_valid_frame &&
        (i->received_invalid_frame ||
         !valid_frame_type(i->frame_type) ||
         i->source_address == 255u))
        return false;
    if (i->queued_frame_available &&
        (!valid_frame_type(i->queued_frame_type) ||
         i->queued_frame_type == AVIC_MSTP_FSM_UNKNOWN ||
         i->queued_frame_type == AVIC_MSTP_FSM_TOKEN ||
         i->queued_frame_type == AVIC_MSTP_FSM_POLL_FOR_MASTER ||
         i->queued_frame_type == AVIC_MSTP_FSM_REPLY_TO_POLL ||
         (i->queued_frame_expects_reply !=
          (i->queued_frame_type == AVIC_MSTP_FSM_TEST_REQUEST ||
           i->queued_frame_type == AVIC_MSTP_FSM_DATA_EXPECTING_REPLY)) ||
         (i->queued_frame_is_broadcast != (i->queued_destination_address == 255u)) ||
         (i->queued_frame_is_broadcast &&
          (i->queued_frame_expects_reply ||
           i->queued_frame_type != AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY)) ||
         (!i->queued_frame_is_broadcast &&
          i->queued_destination_address == 255u)))
        return false;

    o->previous_state = f->state;
    o->next_state = f->state;
    o->action = AVIC_MSTP_FSM_ACTION_NONE;
    o->state_changed = false;
    o->source_address = f->timing.station_address;
    o->destination_address = 255u;
    o->outbound_frame_type = AVIC_MSTP_FSM_UNKNOWN;
    switch (f->state) {
    case AVIC_MSTP_MAC_INITIALIZE:
        f->next_station = f->timing.station_address;
        f->poll_station = f->timing.station_address;
        f->token_count = f->timing.poll_interval_tokens;
        f->sole_master = false;
        move(f, o, AVIC_MSTP_MAC_IDLE, AVIC_MSTP_FSM_ACTION_NONE);
        break;

    case AVIC_MSTP_MAC_IDLE:
        if (i->silence_ms >= f->timing.no_token_timeout_ms) {
            f->retry_count = 0u;
            move(f, o, AVIC_MSTP_MAC_NO_TOKEN, AVIC_MSTP_FSM_ACTION_NONE);
        } else if (i->received_invalid_frame) {
            o->action = AVIC_MSTP_FSM_ACTION_NONE;
        } else if (i->received_valid_frame) {
            if (!addressed_here_or_broadcast(f, i) ||
                (i->destination_address == 255u &&
                 (i->frame_type == AVIC_MSTP_FSM_TOKEN ||
                  i->frame_type == AVIC_MSTP_FSM_TEST_REQUEST)) ||
                i->frame_type == AVIC_MSTP_FSM_UNKNOWN) {
                o->action = AVIC_MSTP_FSM_ACTION_NONE;
            } else if (addressed_here(f, i) &&
                       i->frame_type == AVIC_MSTP_FSM_TOKEN) {
                f->frame_count = 0u;
                f->sole_master = false;
                move(f, o, AVIC_MSTP_MAC_USE_TOKEN, AVIC_MSTP_FSM_ACTION_NONE);
            } else if (addressed_here(f, i) &&
                       i->frame_type == AVIC_MSTP_FSM_POLL_FOR_MASTER) {
                move(f, o, AVIC_MSTP_MAC_IDLE,
                     AVIC_MSTP_FSM_ACTION_SEND_REPLY_TO_POLL);
            } else if (addressed_here_or_broadcast(f, i) &&
                       no_reply_type(i->frame_type)) {
                o->action = AVIC_MSTP_FSM_ACTION_DELIVER_FRAME;
            } else if (i->destination_address == 255u &&
                       i->frame_type == AVIC_MSTP_FSM_DATA_EXPECTING_REPLY) {
                o->action = AVIC_MSTP_FSM_ACTION_DELIVER_FRAME;
            } else if (addressed_here(f, i) && request_type(i->frame_type)) {
                f->pending_reply_address = i->source_address;
                f->pending_reply_type = i->frame_type == AVIC_MSTP_FSM_TEST_REQUEST
                    ? AVIC_MSTP_FSM_TEST_RESPONSE
                    : AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
                move(f, o, AVIC_MSTP_MAC_ANSWER_DATA_REQUEST,
                     AVIC_MSTP_FSM_ACTION_DELIVER_FRAME);
            }
        }
        break;

    case AVIC_MSTP_MAC_USE_TOKEN:
        if (!i->queued_frame_available) {
            f->frame_count = f->timing.max_info_frames;
            move(f, o, AVIC_MSTP_MAC_DONE_WITH_TOKEN,
                 AVIC_MSTP_FSM_ACTION_NONE);
        } else if (i->queued_frame_expects_reply && !i->queued_frame_is_broadcast) {
            ++f->frame_count;
            f->expected_reply_address = i->queued_destination_address;
            f->expected_reply_type = i->queued_frame_type == AVIC_MSTP_FSM_TEST_REQUEST
                ? AVIC_MSTP_FSM_TEST_RESPONSE
                : AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
            move(f, o, AVIC_MSTP_MAC_WAIT_FOR_REPLY,
                 AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME);
        } else {
            ++f->frame_count;
            move(f, o, AVIC_MSTP_MAC_DONE_WITH_TOKEN,
                 AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME);
        }
        break;

    case AVIC_MSTP_MAC_WAIT_FOR_REPLY:
        if (i->silence_ms >= f->timing.reply_timeout_ms) {
            f->frame_count = f->timing.max_info_frames;
            move(f, o, AVIC_MSTP_MAC_DONE_WITH_TOKEN,
                 AVIC_MSTP_FSM_ACTION_REQUEST_FAILED);
        } else if (i->received_invalid_frame) {
            f->frame_count = f->timing.max_info_frames;
            move(f, o, AVIC_MSTP_MAC_DONE_WITH_TOKEN,
                 AVIC_MSTP_FSM_ACTION_REQUEST_FAILED);
        } else if (i->received_valid_frame && addressed_here(f, i) &&
                   i->source_address == f->expected_reply_address &&
                   (i->frame_type == f->expected_reply_type ||
                    i->frame_type == AVIC_MSTP_FSM_REPLY_POSTPONED)) {
            move(f, o, AVIC_MSTP_MAC_DONE_WITH_TOKEN,
                 AVIC_MSTP_FSM_ACTION_DELIVER_FRAME);
        } else if (i->received_valid_frame) {
            move(f, o, AVIC_MSTP_MAC_IDLE, AVIC_MSTP_FSM_ACTION_DROP_TOKEN);
        }
        break;

    case AVIC_MSTP_MAC_DONE_WITH_TOKEN:
        if (f->frame_count < f->timing.max_info_frames) {
            move(f, o, AVIC_MSTP_MAC_USE_TOKEN, AVIC_MSTP_FSM_ACTION_NONE);
        } else if (!f->sole_master && f->next_station == f->timing.station_address) {
            f->poll_station = next_address(f);
            f->retry_count = 0u;
            move(f, o, AVIC_MSTP_MAC_POLL_FOR_MASTER,
                 AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER);
        } else if (f->sole_master &&
                   f->token_count < (uint16_t)(f->timing.poll_interval_tokens - 1u)) {
            f->frame_count = 0u;
            ++f->token_count;
            move(f, o, AVIC_MSTP_MAC_USE_TOKEN, AVIC_MSTP_FSM_ACTION_NONE);
        } else if ((!f->sole_master &&
                    f->frame_count >= f->timing.max_info_frames &&
                    f->token_count < (uint16_t)(f->timing.poll_interval_tokens - 1u)) ||
                   f->next_station == next_address(f)) {
            ++f->token_count;
            f->retry_count = 0u;
            move(f, o, AVIC_MSTP_MAC_PASS_TOKEN,
                 AVIC_MSTP_FSM_ACTION_SEND_TOKEN);
        } else if (f->token_count >= (uint16_t)(f->timing.poll_interval_tokens - 1u) &&
                   after_address(f, f->poll_station) != f->next_station) {
            f->poll_station = after_address(f, f->poll_station);
            f->retry_count = 0u;
            move(f, o, AVIC_MSTP_MAC_POLL_FOR_MASTER,
                 AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER);
        } else if (f->token_count >= (uint16_t)(f->timing.poll_interval_tokens - 1u) &&
                   !f->sole_master) {
            f->poll_station = f->timing.station_address;
            f->token_count = 1u;
            f->retry_count = 0u;
            move(f, o, AVIC_MSTP_MAC_PASS_TOKEN, AVIC_MSTP_FSM_ACTION_SEND_TOKEN);
        } else {
            f->poll_station = after_address(f, f->next_station);
            f->next_station = f->timing.station_address;
            f->token_count = 1u;
            f->retry_count = 0u;
            move(f, o, AVIC_MSTP_MAC_POLL_FOR_MASTER,
                 AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER);
        }
        break;

    case AVIC_MSTP_MAC_PASS_TOKEN:
        if (i->silence_ms < f->timing.usage_timeout_ms &&
            i->event_count > f->timing.min_activity_octets) {
            move(f, o, AVIC_MSTP_MAC_IDLE, AVIC_MSTP_FSM_ACTION_NONE);
        } else if (i->silence_ms >= f->timing.usage_timeout_ms &&
                   f->retry_count < f->timing.token_retries) {
            ++f->retry_count;
            move(f, o, AVIC_MSTP_MAC_PASS_TOKEN, AVIC_MSTP_FSM_ACTION_SEND_TOKEN);
        } else if (i->silence_ms >= f->timing.usage_timeout_ms &&
                   f->retry_count >= f->timing.token_retries) {
            {
                const uint8_t successor = after_address(f, f->next_station);
                /* Skip TS if the failed successor wraps directly onto ourselves. */
                f->poll_station = successor == f->timing.station_address
                    ? next_address(f) : successor;
            }
            f->next_station = f->timing.station_address;
            f->retry_count = 0u;
            f->token_count = 0u;
            move(f, o, AVIC_MSTP_MAC_POLL_FOR_MASTER,
                 AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER);
        }
        break;

    case AVIC_MSTP_MAC_NO_TOKEN: {
        const uint32_t start = avic_mstp_mac_token_slot_start_ms(&f->timing);
        const uint32_t end = avic_mstp_mac_token_slot_end_ms(&f->timing);
        if (i->silence_ms < start &&
            i->event_count > f->timing.min_activity_octets) {
            move(f, o, AVIC_MSTP_MAC_IDLE, AVIC_MSTP_FSM_ACTION_NONE);
        } else if (i->silence_ms >= start && i->silence_ms < end) {
            f->poll_station = next_address(f);
            f->next_station = f->timing.station_address;
            f->retry_count = 0u;
            f->token_count = 0u;
            move(f, o, AVIC_MSTP_MAC_POLL_FOR_MASTER,
                 AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER);
        }
        break;
    }

    case AVIC_MSTP_MAC_POLL_FOR_MASTER:
        if (i->received_valid_frame) {
            if (addressed_here(f, i) &&
                i->frame_type == AVIC_MSTP_FSM_REPLY_TO_POLL &&
                i->source_address == f->poll_station &&
                i->source_address <= f->timing.max_master &&
                i->source_address != f->timing.station_address) {
                f->sole_master = false;
                f->next_station = i->source_address;
                f->poll_station = f->timing.station_address;
                f->token_count = 0u;
                f->retry_count = 0u;
                move(f, o, AVIC_MSTP_MAC_PASS_TOKEN,
                     AVIC_MSTP_FSM_ACTION_SEND_TOKEN);
            } else {
                move(f, o, AVIC_MSTP_MAC_IDLE, AVIC_MSTP_FSM_ACTION_DROP_TOKEN);
            }
        } else if (f->sole_master &&
                   (i->silence_ms >= f->timing.usage_timeout_ms ||
                    i->received_invalid_frame)) {
            f->frame_count = 0u;
            move(f, o, AVIC_MSTP_MAC_USE_TOKEN, AVIC_MSTP_FSM_ACTION_NONE);
        } else if (!f->sole_master &&
                   f->next_station != f->timing.station_address &&
                   (i->silence_ms >= f->timing.usage_timeout_ms ||
                    i->received_invalid_frame)) {
            f->retry_count = 0u;
            move(f, o, AVIC_MSTP_MAC_PASS_TOKEN, AVIC_MSTP_FSM_ACTION_SEND_TOKEN);
        } else if (!f->sole_master &&
                   f->next_station == f->timing.station_address &&
                   (i->silence_ms >= f->timing.usage_timeout_ms ||
                    i->received_invalid_frame)) {
            if (after_address(f, f->poll_station) != f->timing.station_address) {
                f->poll_station = after_address(f, f->poll_station);
                move(f, o, AVIC_MSTP_MAC_POLL_FOR_MASTER,
                     AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER);
            } else {
                f->sole_master = true;
                f->frame_count = 0u;
                move(f, o, AVIC_MSTP_MAC_USE_TOKEN, AVIC_MSTP_FSM_ACTION_NONE);
            }
        }
        break;

    case AVIC_MSTP_MAC_ANSWER_DATA_REQUEST:
        if (i->reply_available && i->request_elapsed_ms <= f->timing.reply_delay_ms) {
            move(f, o, AVIC_MSTP_MAC_IDLE, AVIC_MSTP_FSM_ACTION_SEND_REPLY);
        } else if (i->release_request ||
                   i->request_elapsed_ms >= f->timing.reply_delay_ms) {
            move(f, o, AVIC_MSTP_MAC_IDLE,
                 AVIC_MSTP_FSM_ACTION_SEND_REPLY_POSTPONED);
        }
        break;

    default:
        return false;
    }
    o->next_state = f->state;
    o->state_changed = o->previous_state != o->next_state;
    switch (o->action) {
    case AVIC_MSTP_FSM_ACTION_SEND_TOKEN:
        o->destination_address = f->next_station;
        o->outbound_frame_type = AVIC_MSTP_FSM_TOKEN;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER:
        o->destination_address = f->poll_station;
        o->outbound_frame_type = AVIC_MSTP_FSM_POLL_FOR_MASTER;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_REPLY_TO_POLL:
        o->destination_address = i->source_address;
        o->outbound_frame_type = AVIC_MSTP_FSM_REPLY_TO_POLL;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME:
        o->destination_address = i->queued_destination_address;
        o->outbound_frame_type = i->queued_frame_type;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_REPLY:
        o->destination_address = f->pending_reply_address;
        o->outbound_frame_type = f->pending_reply_type;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_REPLY_POSTPONED:
        o->destination_address = f->pending_reply_address;
        o->outbound_frame_type = AVIC_MSTP_FSM_REPLY_POSTPONED;
        break;
    default:
        break;
    }
    return true;
}
