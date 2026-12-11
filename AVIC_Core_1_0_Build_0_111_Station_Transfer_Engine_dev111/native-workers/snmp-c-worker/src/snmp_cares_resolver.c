#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include "snmp_cares_resolver.h"

#include <string.h>
#include <time.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <windows.h>
#else
#include <sys/select.h>
#include <sys/time.h>
#endif

/* c-ares library init/cleanup is process-global; this Worker permits one owner. */
static int g_library_claimed;

static uint64_t monotonic_ms(void) {
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0u;
    return (uint64_t)ts.tv_sec * 1000u + (uint64_t)ts.tv_nsec / 1000000u;
#endif
}

static void socket_state(void *data, ares_socket_t fd, int rd, int wr) {
    avic_snmp_cares_resolver *r = (avic_snmp_cares_resolver *)data;
    size_t i;
    if (!r) return;
#ifndef _WIN32
    if (fd < 0 || fd >= FD_SETSIZE) { r->socket_overflow = 1; return; }
#endif
    for (i = 0; i < r->socket_count; i++) {
        if (r->sockets[i] == fd) break;
    }
    if (!rd && !wr) {
        if (i < r->socket_count) {
            size_t last = --r->socket_count;
            r->sockets[i] = r->sockets[last];
            r->readable[i] = r->readable[last];
            r->writable[i] = r->writable[last];
        }
        return;
    }
    if (i == r->socket_count) {
        if (r->socket_count >= AVIC_SNMP_CARES_MAX_SOCKETS) {
            r->socket_overflow = 1;
            return;
        }
        r->sockets[i] = fd;
        r->socket_count++;
    }
    r->readable[i] = (unsigned char)(rd != 0);
    r->writable[i] = (unsigned char)(wr != 0);
}

static void resolved(void *arg, int status, int timeouts,
                     struct ares_addrinfo *info) {
    avic_snmp_cares_resolver *r = (avic_snmp_cares_resolver *)arg;
    struct ares_addrinfo_node *node;
    struct sockaddr_storage copy;
    ares_socklen_t length = 0;
    avic_snmp_resolver_status guard_status;
    uint64_t now = monotonic_ms();
    (void)timeouts;
    if (!r || !r->initialized) {
        if (info) ares_freeaddrinfo(info);
        return;
    }
    memset(&copy, 0, sizeof(copy));
    node = info ? info->nodes : NULL;
    if (status == ARES_SUCCESS && node && node->ai_addr &&
        node->ai_addrlen > 0 &&
        node->ai_addrlen <= (ares_socklen_t)sizeof(copy)) {
        memcpy(&copy, node->ai_addr, (size_t)node->ai_addrlen);
        length = node->ai_addrlen;
    } else if (status == ARES_SUCCESS) {
        status = ARES_ENODATA;
    }
    guard_status = now == 0u
        ? AVIC_SNMP_RESOLVER_INVALID_ARGUMENT
        : avic_snmp_resolver_complete(&r->guard, &r->active_token, now);
    r->callback_pending = 1;
    r->callback_dispatching = 1;
    if (r->result) {
        if (guard_status == AVIC_SNMP_RESOLVER_OK) {
            r->result(r->result_user, status,
                      (const struct sockaddr *)&copy, length);
        } else {
            int rejected_status = guard_status == AVIC_SNMP_RESOLVER_LATE
                ? ARES_ETIMEOUT
                : (r->callback_override_status ? r->callback_override_status : ARES_ECANCELLED);
            r->result(r->result_user, rejected_status, NULL, 0);
        }
    }
    r->callback_dispatching = 0;
    if (info) ares_freeaddrinfo(info);
}

avic_snmp_cares_status avic_snmp_cares_resolver_init(
    avic_snmp_cares_resolver *r, uint64_t generation, uint64_t epoch) {
    struct ares_options options;
    int mask;
    int rc;
    if (!r || generation == 0u || epoch == 0u)
        return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (g_library_claimed) return AVIC_SNMP_CARES_BUSY;
    g_library_claimed = 1;
    memset(r, 0, sizeof(*r));
    rc = ares_library_init(ARES_LIB_INIT_ALL);
    if (rc != ARES_SUCCESS) { g_library_claimed = 0; return AVIC_SNMP_CARES_LIBRARY_FAILED; }
    r->library_owned = 1;
    memset(&options, 0, sizeof(options));
    options.timeout = 2000;
    options.tries = 2;
    options.sock_state_cb = socket_state;
    options.sock_state_cb_data = r;
    mask = ARES_OPT_TIMEOUTMS | ARES_OPT_TRIES | ARES_OPT_SOCK_STATE_CB;
    rc = ares_init_options(&r->channel, &options, mask);
    if (rc != ARES_SUCCESS) {
        ares_library_cleanup();
        g_library_claimed = 0;
        memset(r, 0, sizeof(*r));
        return AVIC_SNMP_CARES_CHANNEL_FAILED;
    }
    avic_snmp_resolver_guard_init(&r->guard, generation, epoch);
    r->initialized = 1;
    return AVIC_SNMP_CARES_OK;
}

avic_snmp_cares_status avic_snmp_cares_resolver_submit(
    avic_snmp_cares_resolver *r, const char *hostname,
    const avic_snmp_resolver_token *token,
    avic_snmp_cares_result_fn callback, void *callback_user) {
    struct ares_addrinfo_hints hints;
    if (!r || !r->initialized || !hostname || !*hostname ||
        strlen(hostname) > 253u || !token || !callback)
        return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (r->callback_pending || r->callback_dispatching) return AVIC_SNMP_CARES_BUSY;
    if (avic_snmp_resolver_begin(&r->guard, token) != AVIC_SNMP_RESOLVER_OK)
        return AVIC_SNMP_CARES_BUSY;
    r->active_token = *token;
    r->result = callback;
    r->result_user = callback_user;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_DGRAM;
    hints.ai_protocol = IPPROTO_UDP;
    ares_getaddrinfo(r->channel, hostname, NULL, &hints, resolved, r);
    return AVIC_SNMP_CARES_OK;
}

static int cancel_and_drain(avic_snmp_cares_resolver *r) {
    ares_cancel(r->channel);
    if (!r->callback_pending &&
        ares_process_fds(r->channel, NULL, 0u, ARES_PROCESS_FLAG_NONE) != ARES_SUCCESS)
        return -1;
    return r->callback_pending ? 1 : 0;
}

avic_snmp_cares_status avic_snmp_cares_resolver_step(
    avic_snmp_cares_resolver *r, uint32_t max_wait_ms) {
    fd_set read_set;
    fd_set write_set;
    struct timeval timeout;
    struct timeval max_timeout;
    struct timeval *ares_timeout_value;
    ares_fd_events_t events[AVIC_SNMP_CARES_MAX_SOCKETS];
    size_t i;
    size_t event_count = 0;
#ifndef _WIN32
    int max_fd = -1;
#endif
    int rc;
    uint32_t wait_ms = max_wait_ms > 1000u ? 1000u : max_wait_ms;
    if (!r || !r->initialized) return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (r->callback_dispatching) return AVIC_SNMP_CARES_BUSY;
    if (r->guard.state == AVIC_SNMP_RESOLVER_PENDING) {
        uint64_t now = monotonic_ms();
        if (now == 0u) return AVIC_SNMP_CARES_IO_FAILED;
        if (now >= r->active_token.absolute_deadline_ms) {
            avic_snmp_resolver_status cancel_status =
                avic_snmp_resolver_cancel(&r->guard, r->active_token.request_id);
            if (cancel_status != AVIC_SNMP_RESOLVER_CANCEL_PENDING)
                return AVIC_SNMP_CARES_BUSY;
            r->callback_override_status = ARES_ETIMEOUT;
            {
                int drained = cancel_and_drain(r);
                if (drained < 0) return AVIC_SNMP_CARES_IO_FAILED;
                return drained ? AVIC_SNMP_CARES_CANCELLED : AVIC_SNMP_CARES_BUSY;
            }
        }
    }
    if (r->socket_overflow) return AVIC_SNMP_CARES_CAPACITY;
    FD_ZERO(&read_set);
    FD_ZERO(&write_set);
    for (i = 0; i < r->socket_count; i++) {
        ares_socket_t fd = r->sockets[i];
#ifndef _WIN32
        if (fd > max_fd) max_fd = (int)fd;
#endif
        if (r->readable[i]) FD_SET(fd, &read_set);
        if (r->writable[i]) FD_SET(fd, &write_set);
    }
    max_timeout.tv_sec = (long)(wait_ms / 1000u);
    max_timeout.tv_usec = (long)((wait_ms % 1000u) * 1000u);
    timeout = max_timeout;
    ares_timeout_value = ares_timeout(r->channel, &max_timeout, &timeout);
    if (ares_timeout_value) timeout = *ares_timeout_value;
    rc = select(
#ifdef _WIN32
        0,
#else
        max_fd + 1,
#endif
        &read_set, &write_set, NULL, &timeout);
    if (rc < 0) return AVIC_SNMP_CARES_IO_FAILED;
    if (rc > 0) {
        for (i = 0; i < r->socket_count; i++) {
            unsigned int flags = 0;
            if (r->readable[i] && FD_ISSET(r->sockets[i], &read_set))
                flags |= ARES_FD_EVENT_READ;
            if (r->writable[i] && FD_ISSET(r->sockets[i], &write_set))
                flags |= ARES_FD_EVENT_WRITE;
            if (flags) {
                events[event_count].fd = r->sockets[i];
                events[event_count].events = flags;
                event_count++;
            }
        }
    }
    if (ares_process_fds(r->channel, event_count ? events : NULL, event_count,
                         ARES_PROCESS_FLAG_NONE) != ARES_SUCCESS)
        return AVIC_SNMP_CARES_IO_FAILED;
    return AVIC_SNMP_CARES_OK;
}


avic_snmp_cares_status avic_snmp_cares_resolver_fence(
    avic_snmp_cares_resolver *r, uint64_t generation, uint64_t epoch) {
    avic_snmp_resolver_status status;
    if (!r || !r->initialized || generation == 0u || epoch == 0u)
        return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (r->callback_dispatching) return AVIC_SNMP_CARES_BUSY;
    status = avic_snmp_resolver_fence(&r->guard, generation, epoch);
    if (status == AVIC_SNMP_RESOLVER_INVALID_ARGUMENT)
        return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (status == AVIC_SNMP_RESOLVER_CANCEL_PENDING) {
        r->callback_override_status = ARES_ECANCELLED;
        {
            int drained = cancel_and_drain(r);
            if (drained < 0) return AVIC_SNMP_CARES_IO_FAILED;
            return drained ? AVIC_SNMP_CARES_CANCELLED : AVIC_SNMP_CARES_BUSY;
        }
    }
    return AVIC_SNMP_CARES_OK;
}

avic_snmp_cares_status avic_snmp_cares_resolver_cancel(
    avic_snmp_cares_resolver *r, uint64_t request_id) {
    avic_snmp_resolver_status status;
    if (!r || !r->initialized) return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (r->callback_dispatching) return AVIC_SNMP_CARES_BUSY;
    status = avic_snmp_resolver_cancel(&r->guard, request_id);
    if (status != AVIC_SNMP_RESOLVER_CANCEL_PENDING)
        return AVIC_SNMP_CARES_BUSY;
    r->callback_override_status = ARES_ECANCELLED;
    {
        int drained = cancel_and_drain(r);
        if (drained < 0) return AVIC_SNMP_CARES_IO_FAILED;
        return drained ? AVIC_SNMP_CARES_CANCELLED : AVIC_SNMP_CARES_BUSY;
    }
}

avic_snmp_cares_status avic_snmp_cares_resolver_retire(
    avic_snmp_cares_resolver *r) {
    if (!r || !r->initialized) return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (r->callback_dispatching) return AVIC_SNMP_CARES_BUSY;
    if (!r->callback_pending ||
        avic_snmp_resolver_retire(&r->guard) != AVIC_SNMP_RESOLVER_OK)
        return AVIC_SNMP_CARES_BUSY;
    r->callback_pending = 0;
    r->callback_override_status = 0;
    r->result = NULL;
    r->result_user = NULL;
    memset(&r->active_token, 0, sizeof(r->active_token));
    return AVIC_SNMP_CARES_OK;
}

avic_snmp_cares_status avic_snmp_cares_resolver_destroy(
    avic_snmp_cares_resolver *r) {
    if (!r || !r->initialized) return AVIC_SNMP_CARES_INVALID_ARGUMENT;
    if (r->callback_dispatching || r->guard.state != AVIC_SNMP_RESOLVER_IDLE || r->callback_pending)
        return AVIC_SNMP_CARES_BUSY;
    ares_destroy(r->channel);
    r->channel = NULL;
    if (r->library_owned) ares_library_cleanup();
    g_library_claimed = 0;
    memset(r, 0, sizeof(*r));
    return AVIC_SNMP_CARES_OK;
}
