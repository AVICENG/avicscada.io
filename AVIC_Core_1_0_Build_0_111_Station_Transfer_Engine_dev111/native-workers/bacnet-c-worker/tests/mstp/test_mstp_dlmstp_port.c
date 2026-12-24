#if defined(__linux__)
#define _XOPEN_SOURCE 700
#endif

#include "mstp_dlmstp_port.h"

#include <stdio.h>
#include <string.h>

#if defined(__linux__)
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>
#endif

int main(void)
{
    avic_mstp_dlmstp_port session;
    BACNET_ADDRESS source;
    BACNET_NPDU_DATA npdu_data;
    uint8_t npdu[32] = { 0u };
    avic_mstp_config config;

    memset(&session, 0, sizeof(session));
    memset(&source, 0, sizeof(source));
    memset(&npdu_data, 0, sizeof(npdu_data));
    memset(&config, 0, sizeof(config));

    if (avic_mstp_dlmstp_port_start(NULL, (intptr_t)-1, 1u, &config) !=
        AVIC_MSTP_SERIAL_INVALID_ARGUMENT) {
        (void)fprintf(stderr, "null session must fail closed\n");
        return 1;
    }
    if (avic_mstp_dlmstp_port_start(&session, (intptr_t)-1, 1u, &config) !=
        AVIC_MSTP_SERIAL_INVALID_ARGUMENT) {
        (void)fprintf(stderr, "invalid config must fail closed\n");
        return 1;
    }
    if (avic_mstp_dlmstp_port_start(&session, (intptr_t)-1, 0u, &config) !=
        AVIC_MSTP_SERIAL_INVALID_ARGUMENT) {
        (void)fprintf(stderr, "zero generation must fail closed\n");
        return 1;
    }
    if (avic_mstp_dlmstp_port_poll(&session, 1u, &source, npdu,
                                    (uint16_t)sizeof(npdu)) != 0u) {
        (void)fprintf(stderr, "inactive poll must return no NPDU\n");
        return 1;
    }
    if (avic_mstp_dlmstp_port_send(&session, 1u, NULL, &npdu_data, npdu,
                                    sizeof(npdu)) != 0) {
        (void)fprintf(stderr, "inactive send must fail closed\n");
        return 1;
    }
    if (!avic_mstp_dlmstp_port_faulted(NULL)) {
        (void)fprintf(stderr, "null session must report faulted\n");
        return 1;
    }
    avic_mstp_dlmstp_port_stop(NULL, 1u);

#if defined(__linux__)
    {
        int master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC | O_NONBLOCK);
        int slave;
        char *slave_path;
        if (master < 0 || grantpt(master) != 0 || unlockpt(master) != 0) {
            (void)fprintf(stderr, "unable to create PTY pair\n");
            if (master >= 0) (void)close(master);
            return 1;
        }
        slave_path = ptsname(master);
        if (slave_path == NULL) {
            (void)fprintf(stderr, "unable to resolve PTY slave path\n");
            (void)close(master);
            return 1;
        }
        slave = open(slave_path, O_RDWR | O_NOCTTY | O_NONBLOCK);
        if (slave < 0) {
            (void)fprintf(stderr, "unable to open PTY slave\n");
            (void)close(master);
            return 1;
        }
        (void)snprintf(config.serial_port, sizeof(config.serial_port), "%s",
                       slave_path);
        config.baud_rate = 38400u;
        config.node_role = AVIC_MSTP_NODE_MASTER;
        config.station_mac = 5u;
        config.max_master = 127u;
        config.max_info_frames = 1u;
        config.data_bits = 8u;
        config.stop_bits = 1u;
        config.parity = 'N';
        config.direction_control = AVIC_MSTP_DIRECTION_NONE;

        if (avic_mstp_dlmstp_port_start(&session, (intptr_t)slave, 41u,
                                         &config) != AVIC_MSTP_SERIAL_OK) {
            (void)fprintf(stderr, "upstream dlmstp failed to start on inherited PTY\n");
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        /* Two independent MS/TP links must retain their own upstream
         * FSM/queue/configuration while the single worker switches contexts. */
        {
            avic_mstp_dlmstp_port second_session;
            avic_mstp_config second_config = config;
            int second_master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC | O_NONBLOCK);
            int second_slave = -1;
            char *second_path = NULL;
            if (second_master < 0 || grantpt(second_master) != 0 ||
                unlockpt(second_master) != 0) {
                (void)fprintf(stderr, "unable to create second PTY pair\n");
                if (second_master >= 0) (void)close(second_master);
                avic_mstp_dlmstp_port_stop(&session, 41u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
            second_path = ptsname(second_master);
            if (second_path != NULL)
                second_slave = open(second_path, O_RDWR | O_NOCTTY | O_NONBLOCK);
            if (second_slave < 0) {
                (void)fprintf(stderr, "unable to open second PTY slave\n");
                (void)close(second_master);
                avic_mstp_dlmstp_port_stop(&session, 41u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
            (void)snprintf(second_config.serial_port,
                sizeof(second_config.serial_port), "%s", second_path);
            second_config.station_mac = 6u;
            memset(&second_session, 0, sizeof(second_session));
            if (avic_mstp_dlmstp_port_start(&second_session,
                    (intptr_t)second_slave, 51u, &second_config) !=
                    AVIC_MSTP_SERIAL_OK) {
                (void)fprintf(stderr, "second independent MS/TP port failed to start\n");
                (void)close(second_slave);
                (void)close(second_master);
                avic_mstp_dlmstp_port_stop(&session, 41u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
            {
                BACNET_ADDRESS peer_address;
                memset(&peer_address, 0, sizeof(peer_address));
                peer_address.mac_len = 1u;
                peer_address.mac[0] = 11u;
                npdu[0] = 0x01u;
                if (session.port.This_Station != config.station_mac ||
                    second_session.port.This_Station != second_config.station_mac ||
                    avic_mstp_dlmstp_port_poll(&session, 41u, &source, npdu,
                        (uint16_t)sizeof(npdu)) != 0u ||
                    avic_mstp_dlmstp_port_poll(&second_session, 51u, &source, npdu,
                        (uint16_t)sizeof(npdu)) != 0u ||
                    avic_mstp_dlmstp_port_send(&session, 41u, &peer_address,
                        &npdu_data, npdu, 1u) != 1 ||
                    avic_mstp_dlmstp_port_send(&second_session, 51u, &peer_address,
                        &npdu_data, npdu, 1u) != 1 ||
                    session.port.This_Station != config.station_mac ||
                    second_session.port.This_Station != second_config.station_mac) {
                    (void)fprintf(stderr,
                        "MS/TP context switching mixed per-port state\n");
                    avic_mstp_dlmstp_port_stop(&second_session, 51u);
                    avic_mstp_dlmstp_port_stop(&session, 41u);
                    (void)close(second_slave);
                    (void)close(second_master);
                    (void)close(slave);
                    (void)close(master);
                    return 1;
                }
            }
            avic_mstp_dlmstp_port_stop(&second_session, 51u);
            if (fcntl(second_slave, F_GETFD) < 0) {
                (void)fprintf(stderr, "second adapter closed Supervisor-owned handle\n");
                (void)close(second_slave);
                (void)close(second_master);
                avic_mstp_dlmstp_port_stop(&session, 41u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
            (void)close(second_slave);
            (void)close(second_master);
        }
        if (session.port.Tframe_abort != 2u) {
            (void)fprintf(stderr, "38400 baud must use upstream 60-bit frame-abort timing\\n");
            avic_mstp_dlmstp_port_stop(&session, 41u);
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        {
            avic_mstp_config slower = config;
            slower.baud_rate = 9600u;
            if (avic_mstp_dlmstp_port_reconfigure(&session, 41u, &slower) !=
                    AVIC_MSTP_SERIAL_OK ||
                session.port.Tframe_abort != 7u) {
                (void)fprintf(stderr, "9600 baud frame-abort timing was not recalculated\\n");
                avic_mstp_dlmstp_port_stop(&session, 41u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
            if (avic_mstp_dlmstp_port_reconfigure(&session, 41u, &config) !=
                    AVIC_MSTP_SERIAL_OK ||
                session.port.Tframe_abort != 2u) {
                (void)fprintf(stderr, "restored baud frame-abort timing was not recalculated\\n");
                avic_mstp_dlmstp_port_stop(&session, 41u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
        }
        {
            BACNET_ADDRESS own_address;
            BACNET_ADDRESS peer_address;
            memset(&own_address, 0, sizeof(own_address));
            memset(&peer_address, 0, sizeof(peer_address));
            own_address.mac_len = 1u;
            own_address.mac[0] = config.station_mac;
            peer_address.mac_len = 1u;
            peer_address.mac[0] = (uint8_t)(config.station_mac + 1u);
            npdu_data.data_expecting_reply = false;
            npdu[0] = 0x01u;
            if (avic_mstp_dlmstp_port_send(&session, 41u, &own_address,
                                            &npdu_data, npdu, 1u) != 0 ||
                avic_mstp_dlmstp_port_send(&session, 41u, &peer_address,
                                            &npdu_data, npdu, 1u) != 1) {
                (void)fprintf(stderr, "own-MAC rejection or unicast NPDU queueing failed\\n");
                avic_mstp_dlmstp_port_stop(&session, 41u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
        }
        avic_mstp_dlmstp_port_stop(&session, 41u);
        if (avic_mstp_dlmstp_port_start(&session, (intptr_t)slave, 42u,
                                         &config) != AVIC_MSTP_SERIAL_OK) {
            (void)fprintf(stderr, "adapter failed to restart on Supervisor-owned handle\\n");
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        {
            uint8_t burst[AVIC_MSTP_POLL_BYTE_BUDGET * 2u];
            memset(burst, 0x55, sizeof(burst));
            if (write(master, burst, sizeof(burst)) != (ssize_t)sizeof(burst)) {
                (void)fprintf(stderr, "unable to inject bounded receive burst\\n");
                avic_mstp_dlmstp_port_stop(&session, 42u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
            (void)avic_mstp_dlmstp_port_poll(&session, 42u, &source, npdu,
                                              (uint16_t)sizeof(npdu));
            if (session.poll_bytes_consumed == 0u ||
                session.poll_bytes_consumed > AVIC_MSTP_POLL_BYTE_BUDGET) {
                (void)fprintf(stderr, "MS/TP poll did not enforce its byte-work budget\\n");
                avic_mstp_dlmstp_port_stop(&session, 42u);
                (void)close(slave);
                (void)close(master);
                return 1;
            }
            {
                uint16_t first_pass = session.poll_bytes_consumed;
                (void)avic_mstp_dlmstp_port_poll(&session, 42u, &source, npdu,
                                                  (uint16_t)sizeof(npdu));
                if (session.poll_bytes_consumed == 0u ||
                    session.poll_bytes_consumed > AVIC_MSTP_POLL_BYTE_BUDGET ||
                    (uint32_t)first_pass + session.poll_bytes_consumed >
                        (uint32_t)sizeof(burst)) {
                    (void)fprintf(stderr, "MS/TP poll budget or deferred-byte handling failed\\n");
                    avic_mstp_dlmstp_port_stop(&session, 42u);
                    (void)close(slave);
                    (void)close(master);
                    return 1;
                }
            }
        }
        npdu[0] = 0x01u;
        if (avic_mstp_dlmstp_port_send(&session, 42u, NULL, &npdu_data,
                                        npdu, 1u) != 1) {
            (void)fprintf(stderr, "broadcast NPDU queueing failed\\n");
            avic_mstp_dlmstp_port_stop(&session, 42u);
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        if (avic_mstp_dlmstp_port_poll(&session, 41u, &source, npdu,
                                        (uint16_t)sizeof(npdu)) != 0u ||
            avic_mstp_dlmstp_port_send(&session, 41u, NULL, &npdu_data, npdu,
                                        sizeof(npdu)) != 0 ||
            avic_mstp_dlmstp_port_reconfigure(&session, 41u, &config) !=
                AVIC_MSTP_SERIAL_INVALID_ARGUMENT) {
            (void)fprintf(stderr, "stale generation was not fenced\\n");
            avic_mstp_dlmstp_port_stop(&session, 42u);
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        avic_mstp_dlmstp_port_stop(&session, 41u);
        if (avic_mstp_dlmstp_port_poll(&session, 42u, &source, npdu,
                                        (uint16_t)sizeof(npdu)) != 0u ||
            avic_mstp_dlmstp_port_faulted(&session)) {
            (void)fprintf(stderr, "stale stop changed the active generation\\n");
            avic_mstp_dlmstp_port_stop(&session, 42u);
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        avic_mstp_dlmstp_port_stop(&session, 42u);
        if (avic_mstp_dlmstp_port_poll(&session, 42u, &source, npdu,
                                        (uint16_t)sizeof(npdu)) != 0u) {
            (void)fprintf(stderr, "stopped session remained active\\n");
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        /* The adapter must not close the Supervisor-owned inherited handle. */
        if (fcntl(slave, F_GETFD) < 0) {
            (void)fprintf(stderr, "adapter closed the inherited handle\n");
            (void)close(slave);
            (void)close(master);
            return 1;
        }
        (void)close(slave);
        (void)close(master);
    }
#endif
    return 0;
}
