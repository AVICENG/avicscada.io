#ifndef AVIC_SNMP_CARES_RESOLVER_H
#define AVIC_SNMP_CARES_RESOLVER_H

#include "snmp_resolver_guard.h"
#include <ares.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_SNMP_CARES_MAX_SOCKETS 16u

typedef enum {
    AVIC_SNMP_CARES_OK = 0,
    AVIC_SNMP_CARES_INVALID_ARGUMENT,
    AVIC_SNMP_CARES_BUSY,
    AVIC_SNMP_CARES_LIBRARY_FAILED,
    AVIC_SNMP_CARES_CHANNEL_FAILED,
    AVIC_SNMP_CARES_CAPACITY,
    AVIC_SNMP_CARES_IO_FAILED,
    AVIC_SNMP_CARES_CANCELLED
} avic_snmp_cares_status;

typedef void (*avic_snmp_cares_result_fn)(
    void *user, int status, const struct sockaddr *address,
    ares_socklen_t address_length);

typedef struct {
    ares_channel_t *channel;
    avic_snmp_resolver_guard guard;
    ares_socket_t sockets[AVIC_SNMP_CARES_MAX_SOCKETS];
    unsigned char readable[AVIC_SNMP_CARES_MAX_SOCKETS];
    unsigned char writable[AVIC_SNMP_CARES_MAX_SOCKETS];
    size_t socket_count;
    avic_snmp_resolver_token active_token;
    avic_snmp_cares_result_fn result;
    void *result_user;
    int initialized;
    int callback_pending;
    int callback_dispatching;
    int library_owned;
    int socket_overflow;
    int callback_override_status;
} avic_snmp_cares_resolver;

/* One resolver instance per Worker process; all calls/callbacks belong to its dedicated owner thread. */
avic_snmp_cares_status avic_snmp_cares_resolver_init(
    avic_snmp_cares_resolver *resolver, uint64_t generation, uint64_t epoch);
avic_snmp_cares_status avic_snmp_cares_resolver_submit(
    avic_snmp_cares_resolver *resolver, const char *hostname,
    const avic_snmp_resolver_token *token,
    avic_snmp_cares_result_fn callback, void *callback_user);
avic_snmp_cares_status avic_snmp_cares_resolver_step(
    avic_snmp_cares_resolver *resolver, uint32_t max_wait_ms);
avic_snmp_cares_status avic_snmp_cares_resolver_fence(
    avic_snmp_cares_resolver *resolver, uint64_t generation, uint64_t epoch);
avic_snmp_cares_status avic_snmp_cares_resolver_cancel(
    avic_snmp_cares_resolver *resolver, uint64_t request_id);
avic_snmp_cares_status avic_snmp_cares_resolver_retire(
    avic_snmp_cares_resolver *resolver);
avic_snmp_cares_status avic_snmp_cares_resolver_destroy(
    avic_snmp_cares_resolver *resolver);

#ifdef __cplusplus
}
#endif
#endif
