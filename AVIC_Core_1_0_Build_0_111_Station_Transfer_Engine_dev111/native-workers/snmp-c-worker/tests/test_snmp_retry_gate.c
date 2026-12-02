#include "snmp_retry_gate.h"

#include <assert.h>
#include <stdio.h>
#ifdef _WIN32
#include <winsock2.h>
#else
#include <errno.h>
#endif

int main(void) {
    const avic_snmp_retry_policy policy = {4u, 100u, 500u, 25u};
#ifdef _WIN32
    const int32_t retryable_native_error = WSAEWOULDBLOCK;
    const int32_t terminal_native_error = WSAEINVAL;
    const int32_t unknown_native_error = WSAECONNRESET;
#else
    const int32_t retryable_native_error = EAGAIN;
    const int32_t terminal_native_error = EINVAL;
    const int32_t unknown_native_error = ECONNREFUSED;
#endif
    uint32_t delay = 777u;

    assert(avic_snmp_retry_plan_for_native_error(
        retryable_native_error, &policy, 1u, 1000u, 5000u, 25u,
        &delay) == AVIC_SNMP_RETRY_YES);
    assert(delay == 125u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_native_error(
        0, &policy, 1u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_native_error(
        terminal_native_error, &policy, 1u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_native_error(
        unknown_native_error, &policy, 1u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_native_error(
        INT32_MAX, &policy, 1u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_native_error(
        retryable_native_error, NULL, 1u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_INVALID_ARGUMENT);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_native_error(
        retryable_native_error, &policy, 4u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_native_error(
        retryable_native_error, &policy, 1u, 4990u, 5000u, 25u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    puts("SNMP native-error retry gate tests passed");
    return 0;
}
