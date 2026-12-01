#include "snmp_cares_resolver.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

typedef struct { int called; int status; int family; } test_result;
static void on_result(void *user, int status, const struct sockaddr *address,
                      ares_socklen_t length) {
    test_result *result = (test_result *)user;
    result->called++;
    result->status = status;
    if (address && length > 0) result->family = address->sa_family;
}
int main(void) {
    avic_snmp_cares_resolver resolver;
    avic_snmp_resolver_token token = {1u, 1u, 1u, UINT64_C(9999999999999)};
    test_result result;
    int i;
    memset(&result, 0, sizeof(result));
    assert(avic_snmp_cares_resolver_init(&resolver, 1u, 1u) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_submit(&resolver, "127.0.0.1", &token,
                                           on_result, &result) == AVIC_SNMP_CARES_OK);
    for (i = 0; i < 4 && !result.called; i++)
        assert(avic_snmp_cares_resolver_step(&resolver, 10u) == AVIC_SNMP_CARES_OK);
    assert(result.called == 1);
    assert(result.status == ARES_SUCCESS);
    assert(result.family == AF_INET);
    assert(avic_snmp_cares_resolver_retire(&resolver) == AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_destroy(&resolver) == AVIC_SNMP_CARES_OK);
    puts("SNMP c-ares resolver adapter tests passed");
    return 0;
}
