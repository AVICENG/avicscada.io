#ifndef AVIC_SNMP_UDP_H
#define AVIC_SNMP_UDP_H
#include <stddef.h>
#include <stdint.h>
struct sockaddr;
#define AVIC_SNMP_UDP_MAX_DATAGRAM 65507u
typedef enum {
    AVIC_SNMP_UDP_OK = 0,
    AVIC_SNMP_UDP_INVALID_ARGUMENT,
    AVIC_SNMP_UDP_RESOLVE_FAILED,
    AVIC_SNMP_UDP_SOCKET_FAILED,
    AVIC_SNMP_UDP_TIMEOUT,
    AVIC_SNMP_UDP_IO_ERROR,
    AVIC_SNMP_UDP_LIMIT_EXCEEDED
} avic_snmp_udp_status;
typedef enum { AVIC_SNMP_ERROR_NONE=0, AVIC_SNMP_ERROR_RETRYABLE, AVIC_SNMP_ERROR_TERMINAL, AVIC_SNMP_ERROR_UNKNOWN } avic_snmp_error_class;
typedef struct { intptr_t native_socket; uint32_t lifecycle_cookie; int32_t last_native_error; uint32_t timeout_ms; uint32_t rejected_peer_datagrams; int open; } avic_snmp_udp;
/* Call once before first open; open rejects uninitialized/already-open handles. */
void avic_snmp_udp_init(avic_snmp_udp *transport);
/* DNS-free socket setup from a numeric resolver result. */
avic_snmp_udp_status avic_snmp_udp_open_resolved(avic_snmp_udp *transport,
                                                 const struct sockaddr *address,
                                                 size_t address_length,
                                                 uint16_t port,
                                                 uint32_t timeout_ms);
avic_snmp_udp_status avic_snmp_udp_open(avic_snmp_udp *transport,
                                        const char *host, uint16_t port,
                                        uint32_t timeout_ms);
avic_snmp_udp_status avic_snmp_udp_exchange(avic_snmp_udp *transport,
                                             const uint8_t *request,
                                             size_t request_length,
                                             uint8_t *response,
                                             size_t response_capacity,
                                             size_t *response_length);
uint16_t avic_snmp_udp_local_port(const avic_snmp_udp *transport);
/* Raw platform error from the last exchange; zero means no native error was captured. */
int32_t avic_snmp_udp_last_native_error(const avic_snmp_udp *transport);
uint32_t avic_snmp_udp_rejected_peer_datagrams(const avic_snmp_udp *transport);
/* Unknown errors are never retryable. Classification is conservative and platform-specific. */
avic_snmp_error_class avic_snmp_udp_classify_error(int32_t native_error);
void avic_snmp_udp_close(avic_snmp_udp *transport);
#endif
