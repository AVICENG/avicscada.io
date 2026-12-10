#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include "snmp_udp.h"
#include <string.h>
#include <stdio.h>
#include <time.h>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
typedef SOCKET avic_socket;
#define AVIC_INVALID_SOCKET INVALID_SOCKET
static int socket_error(void) { return WSAGetLastError(); }
static void close_socket(avic_socket s) { closesocket(s); }
#else
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <sys/select.h>
#include <sys/uio.h>
#include <sys/time.h>
#include <sys/types.h>
#include <unistd.h>
typedef int avic_socket;
#define AVIC_INVALID_SOCKET (-1)
static int socket_error(void) { return errno; }
static void close_socket(avic_socket s) { (void)close(s); }
#endif

static uint64_t monotonic_milliseconds(void) {
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0u;
    return (uint64_t)now.tv_sec * 1000u + (uint64_t)now.tv_nsec / 1000000u;
#endif
}

static int same_peer(const struct sockaddr_storage *expected,
                     const struct sockaddr_storage *actual) {
    if (!expected || !actual || expected->ss_family != actual->ss_family)
        return 0;
    if (expected->ss_family == AF_INET) {
        const struct sockaddr_in *a = (const struct sockaddr_in *)expected;
        const struct sockaddr_in *b = (const struct sockaddr_in *)actual;
        return a->sin_port == b->sin_port &&
               a->sin_addr.s_addr == b->sin_addr.s_addr;
    }
    if (expected->ss_family == AF_INET6) {
        const struct sockaddr_in6 *a = (const struct sockaddr_in6 *)expected;
        const struct sockaddr_in6 *b = (const struct sockaddr_in6 *)actual;
        return a->sin6_port == b->sin6_port &&
               a->sin6_scope_id == b->sin6_scope_id &&
               memcmp(&a->sin6_addr, &b->sin6_addr, sizeof(a->sin6_addr)) == 0;
    }
    return 0;
}

static void count_rejected_peer(avic_snmp_udp *transport) {
    if (transport->rejected_peer_datagrams != UINT32_MAX)
        transport->rejected_peer_datagrams++;
}

#define AVIC_SNMP_UDP_LIFECYCLE_COOKIE UINT32_C(0x41565531)
void avic_snmp_udp_init(avic_snmp_udp *t) {
    if (!t) return;
    t->native_socket = (intptr_t)-1;
    t->lifecycle_cookie = AVIC_SNMP_UDP_LIFECYCLE_COOKIE;
    t->last_native_error = 0;
    t->timeout_ms = 0;
    t->rejected_peer_datagrams = 0;
    t->open = 0;
}
int32_t avic_snmp_udp_last_native_error(const avic_snmp_udp *t) {
    if (!t || t->lifecycle_cookie != AVIC_SNMP_UDP_LIFECYCLE_COOKIE) return 0;
    return t->last_native_error;
}
uint32_t avic_snmp_udp_rejected_peer_datagrams(const avic_snmp_udp *t) {
    if (!t || t->lifecycle_cookie != AVIC_SNMP_UDP_LIFECYCLE_COOKIE) return 0u;
    return t->rejected_peer_datagrams;
}
avic_snmp_error_class avic_snmp_udp_classify_error(int32_t error) {
    if (error == 0) return AVIC_SNMP_ERROR_NONE;
#ifdef _WIN32
    if (error == WSAEINTR || error == WSAEWOULDBLOCK ||
        error == WSAETIMEDOUT || error == WSAENOBUFS)
        return AVIC_SNMP_ERROR_RETRYABLE;
    if (error == WSAEINVAL || error == WSAEACCES ||
        error == WSAEAFNOSUPPORT || error == WSAEADDRNOTAVAIL ||
        error == WSAEMSGSIZE)
        return AVIC_SNMP_ERROR_TERMINAL;
#else
    if (error == EINTR || error == EAGAIN || error == EWOULDBLOCK ||
        error == ETIMEDOUT || error == ENOBUFS)
        return AVIC_SNMP_ERROR_RETRYABLE;
    if (error == EINVAL || error == EACCES || error == EAFNOSUPPORT ||
        error == EADDRNOTAVAIL || error == EMSGSIZE)
        return AVIC_SNMP_ERROR_TERMINAL;
#endif
    return AVIC_SNMP_ERROR_UNKNOWN;
}
static avic_socket unpack_socket(const avic_snmp_udp *t) {
#ifdef _WIN32
    return (SOCKET)(uintptr_t)t->native_socket;
#else
    return (int)t->native_socket;
#endif
}
uint16_t avic_snmp_udp_local_port(const avic_snmp_udp *t) {
    struct sockaddr_storage addr;
#ifdef _WIN32
    int length = (int)sizeof(addr);
#else
    socklen_t length = (socklen_t)sizeof(addr);
#endif
    if (!t || t->lifecycle_cookie != AVIC_SNMP_UDP_LIFECYCLE_COOKIE || !t->open) return 0u;
    memset(&addr, 0, sizeof(addr));
    if (getsockname(unpack_socket(t), (struct sockaddr *)&addr, &length) != 0)
        return 0u;
    if (addr.ss_family == AF_INET)
        return ntohs(((const struct sockaddr_in *)&addr)->sin_port);
    if (addr.ss_family == AF_INET6)
        return ntohs(((const struct sockaddr_in6 *)&addr)->sin6_port);
    return 0u;
}
void avic_snmp_udp_close(avic_snmp_udp *t) {
    if (!t || t->lifecycle_cookie != AVIC_SNMP_UDP_LIFECYCLE_COOKIE) return;
    if (t->open) {
        close_socket(unpack_socket(t));
#ifdef _WIN32
        WSACleanup();
#endif
    }
    t->native_socket = (intptr_t)-1;
    t->open = 0;
}
avic_snmp_udp_status avic_snmp_udp_open_resolved(avic_snmp_udp *t, const struct sockaddr *address, size_t address_length, uint16_t port, uint32_t timeout_ms) {
    struct sockaddr_storage target; avic_socket selected = AVIC_INVALID_SOCKET;
#ifdef _WIN32
    WSADATA data; int target_length;
#else
    socklen_t target_length;
#endif
    if (!t || t->lifecycle_cookie != AVIC_SNMP_UDP_LIFECYCLE_COOKIE || t->open || !address || !port || timeout_ms < 10u || timeout_ms > 60000u || address_length > sizeof(target)) return AVIC_SNMP_UDP_INVALID_ARGUMENT;
    memset(&target, 0, sizeof(target));
    if (address->sa_family == AF_INET && address_length >= sizeof(struct sockaddr_in)) { memcpy(&target,address,sizeof(struct sockaddr_in)); ((struct sockaddr_in *)&target)->sin_port=htons(port);
#ifdef _WIN32
        target_length=(int)sizeof(struct sockaddr_in);
#else
        target_length=(socklen_t)sizeof(struct sockaddr_in);
#endif
    } else if (address->sa_family == AF_INET6 && address_length >= sizeof(struct sockaddr_in6)) { memcpy(&target,address,sizeof(struct sockaddr_in6)); ((struct sockaddr_in6 *)&target)->sin6_port=htons(port);
#ifdef _WIN32
        target_length=(int)sizeof(struct sockaddr_in6);
#else
        target_length=(socklen_t)sizeof(struct sockaddr_in6);
#endif
    } else return AVIC_SNMP_UDP_INVALID_ARGUMENT;
#ifdef _WIN32
    if (WSAStartup(MAKEWORD(2,2),&data)!=0) return AVIC_SNMP_UDP_SOCKET_FAILED;
#endif
#ifdef _WIN32
    selected=WSASocket(target.ss_family,SOCK_DGRAM,IPPROTO_UDP,NULL,0,WSA_FLAG_NO_HANDLE_INHERIT);
#else
    selected=socket(target.ss_family,SOCK_DGRAM,IPPROTO_UDP);
#endif
    if (selected==AVIC_INVALID_SOCKET) {
#ifdef _WIN32
        WSACleanup();
#endif
        return AVIC_SNMP_UDP_SOCKET_FAILED; }
#ifdef _WIN32
    { DWORD ms=(DWORD)timeout_ms; if (setsockopt(selected,SOL_SOCKET,SO_RCVTIMEO,(const char *)&ms,(int)sizeof(ms))!=0 || setsockopt(selected,SOL_SOCKET,SO_SNDTIMEO,(const char *)&ms,(int)sizeof(ms))!=0) { close_socket(selected); WSACleanup(); return AVIC_SNMP_UDP_SOCKET_FAILED; } }
#else
    { struct timeval tv; int flags=fcntl(selected,F_GETFD); tv.tv_sec=(time_t)(timeout_ms/1000u); tv.tv_usec=(suseconds_t)((timeout_ms%1000u)*1000u); if(flags<0 || fcntl(selected,F_SETFD,flags|FD_CLOEXEC)<0 || setsockopt(selected,SOL_SOCKET,SO_RCVTIMEO,&tv,sizeof(tv))<0 || setsockopt(selected,SOL_SOCKET,SO_SNDTIMEO,&tv,sizeof(tv))<0) { close_socket(selected); return AVIC_SNMP_UDP_SOCKET_FAILED; } }
#endif
    if(connect(selected,(const struct sockaddr *)&target,target_length)!=0) { close_socket(selected);
#ifdef _WIN32
        WSACleanup();
#endif
        return AVIC_SNMP_UDP_SOCKET_FAILED; }
#ifdef _WIN32
    t->native_socket=(intptr_t)(uintptr_t)selected;
#else
    t->native_socket=(intptr_t)selected;
#endif
    t->timeout_ms=timeout_ms; t->rejected_peer_datagrams=0u; t->open=1; return AVIC_SNMP_UDP_OK;
}
avic_snmp_udp_status avic_snmp_udp_open(avic_snmp_udp *t, const char *host,
                                        uint16_t port, uint32_t timeout_ms) {
    struct addrinfo hints, *list = NULL, *it;
    char service[6];
    avic_socket selected = AVIC_INVALID_SOCKET;
    int gai;
    if (!t || t->lifecycle_cookie != AVIC_SNMP_UDP_LIFECYCLE_COOKIE || t->open ||
        !host || !*host || strlen(host) > 253u || !port ||
        timeout_ms < 10u || timeout_ms > 60000u)
        return AVIC_SNMP_UDP_INVALID_ARGUMENT;
    t->native_socket = (intptr_t)-1;
#ifdef _WIN32
    {
        WSADATA data;
        if (WSAStartup(MAKEWORD(2, 2), &data) != 0)
            return AVIC_SNMP_UDP_SOCKET_FAILED;
    }
#endif
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_DGRAM;
    hints.ai_protocol = IPPROTO_UDP;
    (void)snprintf(service, sizeof(service), "%u", (unsigned)port);
    gai = getaddrinfo(host, service, &hints, &list);
    if (gai != 0) {
#ifdef _WIN32
        WSACleanup();
#endif
        return AVIC_SNMP_UDP_RESOLVE_FAILED;
    }
    for (it = list; it; it = it->ai_next) {
#ifdef _WIN32
        avic_socket s = WSASocket(it->ai_family, it->ai_socktype,
                                  it->ai_protocol, NULL, 0,
                                  WSA_FLAG_NO_HANDLE_INHERIT);
#else
        avic_socket s = socket(it->ai_family, it->ai_socktype, it->ai_protocol);
#endif
        if (s == AVIC_INVALID_SOCKET) continue;
#ifdef _WIN32
        {
            DWORD ms = (DWORD)timeout_ms;
            if (setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, (const char *)&ms,
                           (int)sizeof(ms)) != 0 ||
                setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, (const char *)&ms,
                           (int)sizeof(ms)) != 0) {
                close_socket(s);
                continue;
            }
        }
#else
        {
            struct timeval tv;
            int flags = fcntl(s, F_GETFD);
            tv.tv_sec = (time_t)(timeout_ms / 1000u);
            tv.tv_usec = (suseconds_t)((timeout_ms % 1000u) * 1000u);
            if (flags < 0 || fcntl(s, F_SETFD, flags | FD_CLOEXEC) < 0 ||
                setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv)) < 0 ||
                setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv)) < 0) {
                close_socket(s);
                continue;
            }
        }
#endif
        /* Connected UDP lets the kernel reject datagrams from other peers. */
        if (connect(s, it->ai_addr, (int)it->ai_addrlen) == 0) {
            selected = s;
            break;
        }
        close_socket(s);
    }
    freeaddrinfo(list);
    if (selected == AVIC_INVALID_SOCKET) {
#ifdef _WIN32
        WSACleanup();
#endif
        return AVIC_SNMP_UDP_SOCKET_FAILED;
    }
#ifdef _WIN32
    t->native_socket = (intptr_t)(uintptr_t)selected;
#else
    t->native_socket = (intptr_t)selected;
#endif
    t->timeout_ms = timeout_ms;
    t->rejected_peer_datagrams = 0u;
    t->open = 1;
    return AVIC_SNMP_UDP_OK;
}
avic_snmp_udp_status avic_snmp_udp_exchange(avic_snmp_udp *t,
                                             const uint8_t *request,
                                             size_t request_length,
                                             uint8_t *response,
                                             size_t response_capacity,
                                             size_t *response_length) {
    avic_socket s;
    struct sockaddr_storage expected_peer;
    uint8_t datagram[AVIC_SNMP_UDP_MAX_DATAGRAM];
    uint64_t deadline_ms;
    uint64_t now_ms;
#ifdef _WIN32
    int sent;
    int received;
    int expected_length;
#else
    ssize_t sent;
    ssize_t received;
    socklen_t expected_length;
#endif
    if (!t || t->lifecycle_cookie != AVIC_SNMP_UDP_LIFECYCLE_COOKIE ||
        !t->open || !request || !request_length || !response ||
        !response_capacity || !response_length)
        return AVIC_SNMP_UDP_INVALID_ARGUMENT;
    *response_length = 0;
    t->last_native_error = 0;
    if (request_length > AVIC_SNMP_UDP_MAX_DATAGRAM ||
        response_capacity > AVIC_SNMP_UDP_MAX_DATAGRAM)
        return AVIC_SNMP_UDP_LIMIT_EXCEEDED;
    s = unpack_socket(t);
#ifdef _WIN32
    sent = send(s, (const char *)request, (int)request_length, 0);
#else
    sent = send(s, request, request_length, 0);
#endif
    if (sent < 0) {
        t->last_native_error = (int32_t)socket_error();
        return AVIC_SNMP_UDP_IO_ERROR;
    }
    if ((size_t)sent != request_length) return AVIC_SNMP_UDP_IO_ERROR;

    memset(&expected_peer, 0, sizeof(expected_peer));
#ifdef _WIN32
    expected_length = (int)sizeof(expected_peer);
#else
    expected_length = (socklen_t)sizeof(expected_peer);
#endif
    if (getpeername(s, (struct sockaddr *)&expected_peer, &expected_length) != 0) {
        t->last_native_error = (int32_t)socket_error();
        return AVIC_SNMP_UDP_IO_ERROR;
    }
    now_ms = monotonic_milliseconds();
    if (now_ms == 0u || t->timeout_ms == 0u ||
        now_ms > UINT64_MAX - (uint64_t)t->timeout_ms) {
#ifdef _WIN32
        t->last_native_error = WSAEINVAL;
#else
        t->last_native_error = EINVAL;
#endif
        return AVIC_SNMP_UDP_IO_ERROR;
    }
    deadline_ms = now_ms + (uint64_t)t->timeout_ms;

    for (;;) {
        struct sockaddr_storage source;
        uint64_t remaining_ms;
        struct timeval wait_timeout;
        fd_set read_fds;
#ifdef _WIN32
        int source_length = (int)sizeof(source);
#else
        struct iovec iov;
        struct msghdr message;
#endif
        now_ms = monotonic_milliseconds();
        if (now_ms == 0u) return AVIC_SNMP_UDP_IO_ERROR;
        if (now_ms >= deadline_ms) {
#ifdef _WIN32
            t->last_native_error = WSAETIMEDOUT;
#else
            t->last_native_error = ETIMEDOUT;
#endif
            return AVIC_SNMP_UDP_TIMEOUT;
        }
        remaining_ms = deadline_ms - now_ms;
        wait_timeout.tv_sec = (time_t)(remaining_ms / 1000u);
        wait_timeout.tv_usec = (suseconds_t)((remaining_ms % 1000u) * 1000u);
        FD_ZERO(&read_fds);
        FD_SET(s, &read_fds);
#ifdef _WIN32
        {
            int ready = select(0, &read_fds, NULL, NULL, &wait_timeout);
            if (ready == SOCKET_ERROR) {
                int error = socket_error();
                t->last_native_error = (int32_t)error;
                if (error == WSAEINTR) continue;
                return AVIC_SNMP_UDP_IO_ERROR;
            }
            if (ready == 0) {
                t->last_native_error = WSAETIMEDOUT;
                return AVIC_SNMP_UDP_TIMEOUT;
            }
        }
#else
        {
            int ready = select(s + 1, &read_fds, NULL, NULL, &wait_timeout);
            if (ready < 0) {
                int error = socket_error();
                if (error == EINTR) continue;
                t->last_native_error = (int32_t)error;
                return AVIC_SNMP_UDP_IO_ERROR;
            }
            if (ready == 0) {
                t->last_native_error = ETIMEDOUT;
                return AVIC_SNMP_UDP_TIMEOUT;
            }
        }
#endif
        memset(&source, 0, sizeof(source));
#ifdef _WIN32
        received = recvfrom(s, (char *)datagram, (int)sizeof(datagram), 0,
                            (struct sockaddr *)&source, &source_length);
        if (received == SOCKET_ERROR) {
            int error = socket_error();
            t->last_native_error = (int32_t)error;
            if (error == WSAEMSGSIZE) {
                if (same_peer(&expected_peer, &source))
                    return AVIC_SNMP_UDP_LIMIT_EXCEEDED;
                count_rejected_peer(t);
                continue;
            }
            if (error == WSAEINTR || error == WSAEWOULDBLOCK) continue;
            return AVIC_SNMP_UDP_IO_ERROR;
        }
#else
        memset(&message, 0, sizeof(message));
        iov.iov_base = datagram;
        iov.iov_len = sizeof(datagram);
        message.msg_name = &source;
        message.msg_namelen = (socklen_t)sizeof(source);
        message.msg_iov = &iov;
        message.msg_iovlen = 1u;
        received = recvmsg(s, &message, MSG_TRUNC);
        if (received < 0) {
            int error = socket_error();
            if (error == EINTR || error == EAGAIN || error == EWOULDBLOCK)
                continue;
            t->last_native_error = (int32_t)error;
            return AVIC_SNMP_UDP_IO_ERROR;
        }
        if (!same_peer(&expected_peer, &source)) {
            count_rejected_peer(t);
            continue;
        }
        if ((message.msg_flags & MSG_TRUNC) != 0 ||
            (size_t)received > sizeof(datagram)) {
            t->last_native_error = (int32_t)EMSGSIZE;
            return AVIC_SNMP_UDP_LIMIT_EXCEEDED;
        }
#endif
        if (!same_peer(&expected_peer, &source)) {
            count_rejected_peer(t);
            continue;
        }
        if (received == 0) return AVIC_SNMP_UDP_IO_ERROR;
        if ((size_t)received > response_capacity) {
#ifdef _WIN32
            t->last_native_error = WSAEMSGSIZE;
#else
            t->last_native_error = EMSGSIZE;
#endif
            return AVIC_SNMP_UDP_LIMIT_EXCEEDED;
        }
        memcpy(response, datagram, (size_t)received);
        *response_length = (size_t)received;
        return AVIC_SNMP_UDP_OK;
    }
}
