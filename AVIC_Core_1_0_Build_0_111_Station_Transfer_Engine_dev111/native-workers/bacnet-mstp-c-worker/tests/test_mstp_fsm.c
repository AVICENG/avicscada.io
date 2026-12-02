#include "mstp_fsm.h"
#include <stdio.h>
#include <string.h>

static int ck(const char *n, int ok) {
    if (!ok) fprintf(stderr, "FAIL %s\n", n);
    return ok;
}
static avic_mstp_fsm_input blank(void) {
    avic_mstp_fsm_input i;
    memset(&i, 0, sizeof(i));
    i.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    return i;
}
static int step(avic_mstp_fsm *f, avic_mstp_fsm_input *i,
                avic_mstp_fsm_action action, avic_mstp_mac_state state) {
    avic_mstp_fsm_output o;
    return avic_mstp_fsm_step(f, i, &o) && o.action == action &&
           o.next_state == state;
}
int main(void) {
    avic_mstp_fsm f;
    avic_mstp_fsm_input i = blank();
    if (!ck("init", avic_mstp_fsm_init(&f, 5, 127, 4, 35) == AVIC_MSTP_MAC_OK)) return 1;
    if (!ck("initialize", step(&f,&i,AVIC_MSTP_FSM_ACTION_NONE,AVIC_MSTP_MAC_IDLE))) return 1;
    i=blank(); i.received_valid_frame=true; i.destination_address=5; i.frame_type=AVIC_MSTP_FSM_TOKEN;
    if (!ck("token_acquired",step(&f,&i,AVIC_MSTP_FSM_ACTION_NONE,AVIC_MSTP_MAC_USE_TOKEN))) return 1;
    i=blank(); i.queued_frame_available=true; i.queued_frame_expects_reply=true;
    if (!ck("send_confirmed",step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME,AVIC_MSTP_MAC_WAIT_FOR_REPLY))) return 1;
    i=blank(); i.received_valid_frame=true; i.destination_address=5; i.frame_type=AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
    if (!ck("reply_received",step(&f,&i,AVIC_MSTP_FSM_ACTION_DELIVER_FRAME,AVIC_MSTP_MAC_DONE_WITH_TOKEN))) return 1;
    i=blank();
    if (!ck("remaining_quota_returns_to_use_token",
        step(&f,&i,AVIC_MSTP_FSM_ACTION_NONE,AVIC_MSTP_MAC_USE_TOKEN))) return 1;
    i=blank();
    if (!ck("empty_queue_exhausts_token_quota",
        step(&f,&i,AVIC_MSTP_FSM_ACTION_NONE,AVIC_MSTP_MAC_DONE_WITH_TOKEN))) return 1;
    i=blank();
    if (!ck("unknown_successor_starts_pfm",
        step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER,AVIC_MSTP_MAC_POLL_FOR_MASTER))) return 1;
    i=blank(); i.received_valid_frame=true; i.destination_address=5; i.source_address=9; i.frame_type=AVIC_MSTP_FSM_REPLY_TO_POLL;
    if (!ck("pfm_reply_pass_token",step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_TOKEN,AVIC_MSTP_MAC_PASS_TOKEN))) return 1;
    i=blank(); i.silence_ms=35;
    if (!ck("retry_token",step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_TOKEN,AVIC_MSTP_MAC_PASS_TOKEN))) return 1;
    i=blank(); i.silence_ms=35;
    if (!ck("failed_successor_repoll",step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER,AVIC_MSTP_MAC_POLL_FOR_MASTER))) return 1;
    i=blank(); i.silence_ms=35;
    if (!ck("pfm_scans_next_mac_address",
        step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER,AVIC_MSTP_MAC_POLL_FOR_MASTER))) return 1;
    f.state=AVIC_MSTP_MAC_WAIT_FOR_REPLY;
    i=blank(); i.silence_ms=255;
    if (!ck("reply_timeout",step(&f,&i,AVIC_MSTP_FSM_ACTION_REQUEST_FAILED,AVIC_MSTP_MAC_DONE_WITH_TOKEN))) return 1;
    f.state=AVIC_MSTP_MAC_IDLE;
    i=blank(); i.received_valid_frame=true; i.destination_address=255; i.frame_type=AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
    if (!ck("broadcast_der_delivered_without_reply_state",step(&f,&i,AVIC_MSTP_FSM_ACTION_DELIVER_FRAME,AVIC_MSTP_MAC_IDLE))) return 1;
    f.state=AVIC_MSTP_MAC_ANSWER_DATA_REQUEST;
    i=blank(); i.reply_available=true; i.request_elapsed_ms=100;
    if (!ck("timely_reply",step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_REPLY,AVIC_MSTP_MAC_IDLE))) return 1;
    f.state=AVIC_MSTP_MAC_ANSWER_DATA_REQUEST;
    i=blank(); i.release_request=true;
    if (!ck("deferred_reply",step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_REPLY_POSTPONED,AVIC_MSTP_MAC_IDLE))) return 1;
    f.state=AVIC_MSTP_MAC_NO_TOKEN;
    i=blank(); i.silence_ms=549; i.event_count=5;
    if (!ck("lower_address_activity_blocks_token_generation",step(&f,&i,AVIC_MSTP_FSM_ACTION_NONE,AVIC_MSTP_MAC_IDLE))) return 1;
    f.state=AVIC_MSTP_MAC_NO_TOKEN;
    i=blank(); i.silence_ms=550;
    if (!ck("own_slot_starts_pfm",step(&f,&i,AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER,AVIC_MSTP_MAC_POLL_FOR_MASTER))) return 1;
    if (!ck("null_rejected",!avic_mstp_fsm_step(NULL,&i,NULL))) return 1;

    /* Malformed decoded-frame metadata must fail closed without mutating FSM. */
    f.state=AVIC_MSTP_MAC_IDLE;
    f.frame_count=2u;
    {
        avic_mstp_fsm before=f;
        avic_mstp_fsm_output out, out_before;
        memset(&out, 0xA5, sizeof(out));
        out_before=out;
        i=blank(); i.received_valid_frame=true; i.received_invalid_frame=true;
        i.source_address=1u; i.destination_address=5u; i.frame_type=AVIC_MSTP_FSM_TOKEN;
        if (!ck("conflicting_valid_invalid_flags_rejected",
                !avic_mstp_fsm_step(&f,&i,&out) &&
                memcmp(&f,&before,sizeof(f))==0 &&
                memcmp(&out,&out_before,sizeof(out))==0)) return 1;

        i=blank(); i.received_valid_frame=true; i.source_address=128u;
        i.destination_address=5u; i.frame_type=AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
        if (!ck("source_out_of_range_rejected",
                !avic_mstp_fsm_step(&f,&i,&out) &&
                memcmp(&f,&before,sizeof(f))==0 &&
                memcmp(&out,&out_before,sizeof(out))==0)) return 1;

        i=blank(); i.received_valid_frame=true; i.source_address=1u;
        i.destination_address=254u; i.frame_type=AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
        if (!ck("destination_reserved_address_rejected",
                !avic_mstp_fsm_step(&f,&i,&out) &&
                memcmp(&f,&before,sizeof(f))==0 &&
                memcmp(&out,&out_before,sizeof(out))==0)) return 1;

        i=blank(); i.received_valid_frame=true; i.source_address=1u;
        i.destination_address=5u; i.frame_type=(avic_mstp_fsm_frame_type)8;
        if (!ck("unknown_frame_enum_rejected",
                !avic_mstp_fsm_step(&f,&i,&out) &&
                memcmp(&f,&before,sizeof(f))==0 &&
                memcmp(&out,&out_before,sizeof(out))==0)) return 1;
    }
    puts("bacnet_mstp_fsm_tests=passed");
    return 0;
}
