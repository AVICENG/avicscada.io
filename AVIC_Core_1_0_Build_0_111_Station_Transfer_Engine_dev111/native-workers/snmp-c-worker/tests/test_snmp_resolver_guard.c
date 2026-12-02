#include "snmp_resolver_guard.h"
#include <assert.h>
#include <stdio.h>

static avic_snmp_resolver_token token(uint64_t id, uint64_t gen,
                                      uint64_t epoch, uint64_t deadline) {
    avic_snmp_resolver_token t;
    t.request_id=id; t.generation=gen; t.epoch=epoch;
    t.absolute_deadline_ms=deadline; return t;
}

static void test_cancel_waits_for_callback(void) {
    avic_snmp_resolver_guard g;
    avic_snmp_resolver_token t=token(1u,10u,20u,500u);
    avic_snmp_resolver_guard_init(&g,10u,20u);
    assert(avic_snmp_resolver_begin(&g,&t)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_cancel(&g,1u)==AVIC_SNMP_RESOLVER_CANCEL_PENDING);
    assert(avic_snmp_resolver_begin(&g,&t)==AVIC_SNMP_RESOLVER_BUSY);
    assert(avic_snmp_resolver_complete(&g,&t,100u)==AVIC_SNMP_RESOLVER_CANCELLED);
    assert(avic_snmp_resolver_retire(&g)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_begin(&g,&t)==AVIC_SNMP_RESOLVER_OK);
}

static void test_fence_rejects_late_old_epoch(void) {
    avic_snmp_resolver_guard g;
    avic_snmp_resolver_token old=token(2u,10u,20u,500u);
    avic_snmp_resolver_token fresh=token(3u,11u,21u,900u);
    avic_snmp_resolver_guard_init(&g,10u,20u);
    assert(avic_snmp_resolver_begin(&g,&old)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_fence(&g,11u,21u)==AVIC_SNMP_RESOLVER_CANCEL_PENDING);
    assert(avic_snmp_resolver_complete(&g,&old,200u)==AVIC_SNMP_RESOLVER_CANCELLED);
    assert(avic_snmp_resolver_retire(&g)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_begin(&g,&fresh)==AVIC_SNMP_RESOLVER_OK);
}

static void test_deadline_and_duplicate_callback(void) {
    avic_snmp_resolver_guard g;
    avic_snmp_resolver_token t=token(4u,1u,1u,100u);
    avic_snmp_resolver_guard_init(&g,1u,1u);
    assert(avic_snmp_resolver_begin(&g,&t)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_complete(&g,&t,100u)==AVIC_SNMP_RESOLVER_LATE);
    assert(avic_snmp_resolver_complete(&g,&t,101u)==AVIC_SNMP_RESOLVER_DUPLICATE_CALLBACK);
    assert(avic_snmp_resolver_retire(&g)==AVIC_SNMP_RESOLVER_OK);
}

static void test_hung_query_remains_pinned_until_process_teardown(void) {
    avic_snmp_resolver_guard g;
    avic_snmp_resolver_token t=token(5u,2u,3u,1000u);
    avic_snmp_resolver_guard_init(&g,2u,3u);
    assert(avic_snmp_resolver_begin(&g,&t)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_cancel(&g,5u)==AVIC_SNMP_RESOLVER_CANCEL_PENDING);
    /* Hang: no callback means the slot remains pinned; only process teardown reclaims it. */
    assert(avic_snmp_resolver_retire(&g)==AVIC_SNMP_RESOLVER_BUSY);
    assert(avic_snmp_resolver_begin(&g,&t)==AVIC_SNMP_RESOLVER_BUSY);
    assert(g.state==AVIC_SNMP_RESOLVER_CANCEL_REQUESTED);
}

static void test_stale_scope_and_bad_inputs(void) {
    avic_snmp_resolver_guard g;
    avic_snmp_resolver_token t=token(6u,7u,8u,900u);
    avic_snmp_resolver_guard_init(&g,7u,8u);
    assert(avic_snmp_resolver_begin(NULL,&t)==AVIC_SNMP_RESOLVER_INVALID_ARGUMENT);
    assert(avic_snmp_resolver_begin(&g,&t)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_fence(&g,0u,9u)==AVIC_SNMP_RESOLVER_INVALID_ARGUMENT);
    assert(avic_snmp_resolver_cancel(&g,999u)==AVIC_SNMP_RESOLVER_NOT_ACTIVE);
}


static void test_mismatched_callback_drains_but_is_rejected(void) {
    avic_snmp_resolver_guard g;
    avic_snmp_resolver_token active=token(7u,3u,4u,900u);
    avic_snmp_resolver_token forged=token(8u,3u,4u,900u);
    avic_snmp_resolver_guard_init(&g,3u,4u);
    assert(avic_snmp_resolver_begin(&g,&active)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_complete(&g,&forged,100u)==AVIC_SNMP_RESOLVER_CALLBACK_TOKEN_MISMATCH);
    assert(avic_snmp_resolver_retire(&g)==AVIC_SNMP_RESOLVER_OK);
    assert(avic_snmp_resolver_complete(&g,&active,101u)==AVIC_SNMP_RESOLVER_DUPLICATE_CALLBACK);
}

int main(void) {
    test_cancel_waits_for_callback();
    test_fence_rejects_late_old_epoch();
    test_deadline_and_duplicate_callback();
    test_hung_query_remains_pinned_until_process_teardown();
    test_stale_scope_and_bad_inputs();
    test_mismatched_callback_drains_but_is_rejected();
    puts("SNMP resolver lifecycle guard tests passed");
    return 0;
}
