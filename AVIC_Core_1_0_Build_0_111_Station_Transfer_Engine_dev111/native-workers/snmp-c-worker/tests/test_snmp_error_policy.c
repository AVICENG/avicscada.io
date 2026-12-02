#include "snmp_udp.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#else
#include <errno.h>
#endif
int main(void) {
    assert(avic_snmp_udp_classify_error(0) == AVIC_SNMP_ERROR_NONE);
#ifdef _WIN32
    assert(avic_snmp_udp_classify_error(WSAEINTR) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(WSAEWOULDBLOCK) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(WSAETIMEDOUT) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(WSAENOBUFS) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(WSAEINVAL) == AVIC_SNMP_ERROR_TERMINAL);
    assert(avic_snmp_udp_classify_error(WSAEACCES) == AVIC_SNMP_ERROR_TERMINAL);
    assert(avic_snmp_udp_classify_error(WSAECONNRESET) == AVIC_SNMP_ERROR_UNKNOWN);
#else
    assert(avic_snmp_udp_classify_error(EINTR) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(EAGAIN) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(EWOULDBLOCK) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(ETIMEDOUT) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(ENOBUFS) == AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_classify_error(EINVAL) == AVIC_SNMP_ERROR_TERMINAL);
    assert(avic_snmp_udp_classify_error(EACCES) == AVIC_SNMP_ERROR_TERMINAL);
    assert(avic_snmp_udp_classify_error(ECONNREFUSED) == AVIC_SNMP_ERROR_UNKNOWN);
    assert(avic_snmp_udp_classify_error(EHOSTUNREACH) == AVIC_SNMP_ERROR_UNKNOWN);
    assert(avic_snmp_udp_classify_error(ENETUNREACH) == AVIC_SNMP_ERROR_UNKNOWN);
#endif
    assert(avic_snmp_udp_classify_error(INT32_MAX) == AVIC_SNMP_ERROR_UNKNOWN);
    puts("SNMP native socket error classification tests passed");
    return 0;
}
