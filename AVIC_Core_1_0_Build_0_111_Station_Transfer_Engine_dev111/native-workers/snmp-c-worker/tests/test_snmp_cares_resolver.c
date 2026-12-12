#include "snmp_cares_resolver.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

typedef struct { int called; int status; int family; avic_snmp_cares_resolver *resolver; avic_snmp_cares_status retire_during_callback; avic_snmp_cares_status destroy_during_callback; } test_result;
static void on_result(void *user, int status, const struct sockaddr *address,
                      ares_socklen_t length) {
    test_result *result = (test_result *)user;
    result->called++;
    result->status = status;
    if (result->resolver) {
        result->retire_during_callback = avic_snmp_cares_resolver_retire(result->resolver);
        result->destroy_during_callback = avic_snmp_cares_resolver_destroy(result->resolver);
    }
    if (address && length > 0) result->family = address->sa_family;
}

static void test_cancel_drains_callback(void) {
    avic_snmp_cares_resolver resolver;
    avic_snmp_resolver_token token = {2u, 4u, 5u, UINT64_C(9999999999999)};
    test_result result;
    memset(&result, 0, sizeof(result));
    result.resolver = &resolver;
    assert(avic_snmp_cares_resolver_init(&resolver, 4u, 5u) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_submit(&resolver, "cancel-me.invalid", &token,
                                           on_result, &result) == AVIC_SNMP_CARES_OK);
    {
        avic_snmp_cares_status cancel_status =
            avic_snmp_cares_resolver_cancel(&resolver, 2u);
        assert(result.called == 1);
        if (cancel_status == AVIC_SNMP_CARES_CANCELLED) {
            assert(result.status == ARES_ECANCELLED);
        } else {
            /* The resolver may complete synchronously before cancellation. */
            assert(cancel_status == AVIC_SNMP_CARES_BUSY);
            assert(result.status != ARES_ECANCELLED);
        }
    }
    assert(avic_snmp_cares_resolver_retire(&resolver) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_destroy(&resolver) == AVIC_SNMP_CARES_OK);
}

static void test_generation_fence_cancels_old_callback(void) {
    avic_snmp_cares_resolver resolver;
    avic_snmp_resolver_token token = {3u, 8u, 9u, UINT64_C(9999999999999)};
    test_result result;
    memset(&result, 0, sizeof(result));
    result.resolver = &resolver;
    assert(avic_snmp_cares_resolver_init(&resolver, 8u, 9u) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_submit(&resolver, "old-epoch.invalid", &token,
                                           on_result, &result) == AVIC_SNMP_CARES_OK);
    {
        int completed_before_fence = result.called == 1;
        avic_snmp_cares_status fence_status =
            avic_snmp_cares_resolver_fence(&resolver, 10u, 11u);
        if (completed_before_fence) {
            /* A synchronous resolver callback has already left the guard pending state. */
            assert(fence_status == AVIC_SNMP_CARES_OK);
            assert(result.called == 1);
            assert(result.status != ARES_ECANCELLED);
        } else {
            assert(fence_status == AVIC_SNMP_CARES_CANCELLED);
            assert(result.called == 1);
            assert(result.status == ARES_ECANCELLED);
        }
    }
    assert(avic_snmp_cares_resolver_retire(&resolver) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_destroy(&resolver) == AVIC_SNMP_CARES_OK);
}

static void test_absolute_deadline_cancels_and_drains(void) {
    avic_snmp_cares_resolver resolver;
    avic_snmp_resolver_token token = {4u, 12u, 13u, UINT64_C(1)};
    test_result result;
    memset(&result, 0, sizeof(result));
    result.resolver = &resolver;
    assert(avic_snmp_cares_resolver_init(&resolver, 12u, 13u) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_submit(&resolver, "deadline.invalid", &token,
                                           on_result, &result) == AVIC_SNMP_CARES_OK);
    /* c-ares may complete local failures synchronously inside submit(). */
    if (!result.called) {
        avic_snmp_cares_status step_status =
            avic_snmp_cares_resolver_step(&resolver, 0u);
        assert(step_status == AVIC_SNMP_CARES_CANCELLED ||
               step_status == AVIC_SNMP_CARES_BUSY);
    }
    assert(result.called == 1);
    assert(result.status == ARES_ETIMEOUT);
    assert(avic_snmp_cares_resolver_retire(&resolver) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_destroy(&resolver) == AVIC_SNMP_CARES_OK);
}
static void test_expired_numeric_lookup_reports_timeout(void) {
    avic_snmp_cares_resolver resolver;
    avic_snmp_resolver_token token = {5u, 14u, 15u, UINT64_C(1)};
    test_result result;
    int i;
    memset(&result, 0, sizeof(result));
    result.resolver = &resolver;
    assert(avic_snmp_cares_resolver_init(&resolver, 14u, 15u) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_submit(&resolver, "127.0.0.1", &token,
                                           on_result, &result) == AVIC_SNMP_CARES_OK);
    for (i = 0; i < 4 && !result.called; i++) {
        avic_snmp_cares_status step_status =
            avic_snmp_cares_resolver_step(&resolver, 0u);
        assert(step_status == AVIC_SNMP_CARES_CANCELLED ||
               step_status == AVIC_SNMP_CARES_BUSY);
    }
    assert(result.called == 1);
    assert(result.status == ARES_ETIMEOUT);
    assert(avic_snmp_cares_resolver_retire(&resolver) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_destroy(&resolver) == AVIC_SNMP_CARES_OK);
}
int main(void) {
    avic_snmp_cares_resolver resolver;
    avic_snmp_cares_resolver second_resolver;
    avic_snmp_resolver_token token = {1u, 1u, 1u, UINT64_C(9999999999999)};
    test_result result;
    int i;
    memset(&result, 0, sizeof(result));
    result.resolver = &resolver;
    assert(avic_snmp_cares_resolver_init(&resolver, 1u, 1u) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_init(&second_resolver, 2u, 2u) == AVIC_SNMP_CARES_BUSY);
    assert(avic_snmp_cares_resolver_submit(&resolver, "127.0.0.1", &token,
                                           on_result, &result) == AVIC_SNMP_CARES_OK);
    for (i = 0; i < 4 && !result.called; i++)
        assert(avic_snmp_cares_resolver_step(&resolver, 10u) == AVIC_SNMP_CARES_OK);
    assert(result.called == 1);
    assert(result.status == ARES_SUCCESS);
    assert(result.family == AF_INET);
    assert(result.retire_during_callback == AVIC_SNMP_CARES_BUSY);
    assert(result.destroy_during_callback == AVIC_SNMP_CARES_BUSY);
    assert(avic_snmp_cares_resolver_retire(&resolver) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_destroy(&resolver) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_init(&second_resolver, 2u, 2u) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_destroy(&second_resolver) == AVIC_SNMP_CARES_OK);
    test_absolute_deadline_cancels_and_drains();
    test_expired_numeric_lookup_reports_timeout();
    test_cancel_drains_callback();
    test_generation_fence_cancels_old_callback();
    puts("SNMP c-ares resolver adapter tests passed");
    return 0;
}
