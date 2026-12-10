#define _POSIX_C_SOURCE 200809L
#include <modbus.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static volatile sig_atomic_t stopping;

static void request_stop(int signal_number) {
    (void)signal_number;
    stopping = 1;
}

int main(int argc, char **argv) {
    int port = 15020;
    if (argc > 2) {
        fprintf(stderr, "usage: %s [port]\n", argv[0]);
        return 2;
    }
    if (argc == 2) {
        char *end = NULL;
        long parsed = strtol(argv[1], &end, 10);
        if (!end || *end != '\0' || parsed < 1 || parsed > 65535) {
            fprintf(stderr, "invalid TCP port: %s\n", argv[1]);
            return 2;
        }
        port = (int)parsed;
    }

    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = request_stop;
    sigemptyset(&action.sa_mask);
    if (sigaction(SIGINT, &action, NULL) != 0
        || sigaction(SIGTERM, &action, NULL) != 0) {
        perror("sigaction");
        return 1;
    }

    modbus_t *context = modbus_new_tcp("127.0.0.1", port);
    if (!context) {
        fprintf(stderr, "modbus_new_tcp failed: %s\n", modbus_strerror(errno));
        return 1;
    }
    modbus_mapping_t *mapping = modbus_mapping_new(16, 16, 64, 64);
    if (!mapping) {
        fprintf(stderr, "modbus_mapping_new failed: %s\n", modbus_strerror(errno));
        modbus_free(context);
        return 1;
    }

    /* Unit 7, holding registers 40001..40002: 21.5 C x10 and 650 Pa.
       Modbus PDU addresses are zero-based: 40001 is address 0. */
    mapping->tab_registers[0] = 215;
    mapping->tab_registers[1] = 650;
    mapping->tab_bits[0] = 1;
    if (modbus_set_slave(context, 7) == -1) {
        fprintf(stderr, "modbus_set_slave failed: %s\n", modbus_strerror(errno));
        modbus_mapping_free(mapping);
        modbus_free(context);
        return 1;
    }

    int server_socket = modbus_tcp_listen(context, 1);
    if (server_socket == -1) {
        fprintf(stderr, "modbus_tcp_listen failed on 127.0.0.1:%d: %s\n",
                port, modbus_strerror(errno));
        modbus_mapping_free(mapping);
        modbus_free(context);
        return 1;
    }
    printf("AVIC Modbus TCP simulator READY endpoint=127.0.0.1:%d unit_id=7 holding[40001]=215 holding[40002]=650 coil[00001]=1\n",
           port);
    fflush(stdout);

    while (!stopping) {
        int client_socket = modbus_tcp_accept(context, &server_socket);
        if (client_socket == -1) {
            if (!stopping) {
                fprintf(stderr, "modbus_tcp_accept failed: %s\n", modbus_strerror(errno));
                close(server_socket);
                modbus_mapping_free(mapping);
                modbus_free(context);
                return 1;
            }
            break;
        }

        uint8_t query[MODBUS_TCP_MAX_ADU_LENGTH];
        while (!stopping) {
            int received = modbus_receive(context, query);
            if (received > 0) {
                if (modbus_reply(context, query, received, mapping) == -1) {
                    if (!stopping)
                        fprintf(stderr, "modbus_reply failed: %s\n", modbus_strerror(errno));
                    break;
                }
            } else {
                if (!stopping)
                    fprintf(stderr, "Modbus client disconnected: %s\n", modbus_strerror(errno));
                break;
            }
        }
        modbus_close(context);
    }

    modbus_close(context);
    close(server_socket);
    modbus_mapping_free(mapping);
    modbus_free(context);
    puts("AVIC Modbus TCP simulator STOPPED");
    return 0;
}
