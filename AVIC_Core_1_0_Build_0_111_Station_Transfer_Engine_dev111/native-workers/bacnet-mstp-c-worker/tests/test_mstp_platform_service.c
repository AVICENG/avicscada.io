#include "mstp_platform_service.h"

#include <stdio.h>
#include <string.h>

typedef struct fake_io_state {
    unsigned configure_calls;
    unsigned read_calls;
    unsigned send_calls;
    intptr_t configured_handle;
    uint8_t rx[AVIC_MSTP_MAX_FRAME_LENGTH];
    size_t rx_length;
    uint8_t tx[AVIC_MSTP_MAX_FRAME_LENGTH];
    size_t tx_length;
    avic_mstp_serial_status configure_result;
    avic_mstp_serial_status read_result;
    avic_mstp_serial_status send_result;
} fake_io_state;

static fake_io_state fake;
static unsigned callback_calls;
static uint64_t callback_generation;
static avic_mstp_frame_type callback_type;

static avic_mstp_serial_status fake_configure(
    intptr_t handle, const avic_mstp_config *config)
{
    (void)config;
    fake.configure_calls++;
    fake.configured_handle = handle;
    return fake.configure_result;
}

static avic_mstp_serial_status fake_read(
    intptr_t handle, uint8_t *buffer, size_t capacity, size_t *bytes_read)
{
    size_t count = fake.rx_length;
    (void)handle;
    fake.read_calls++;
    *bytes_read = 0u;
    if (fake.read_result != AVIC_MSTP_SERIAL_OK) return fake.read_result;
    if (count > capacity) count = capacity;
    if (count > 0u) {
        memcpy(buffer, fake.rx, count);
        memmove(fake.rx, fake.rx + count, fake.rx_length - count);
        fake.rx_length -= count;
        *bytes_read = count;
    }
    return AVIC_MSTP_SERIAL_OK;
}

static avic_mstp_serial_status fake_send(
    intptr_t handle, const uint8_t *frame, size_t length)
{
    (void)handle;
    fake.send_calls++;
    if (fake.send_result != AVIC_MSTP_SERIAL_OK) return fake.send_result;
    if (length > sizeof(fake.tx)) return AVIC_MSTP_SERIAL_IO_FAILED;
    memcpy(fake.tx, frame, length);
    fake.tx_length = length;
    return AVIC_MSTP_SERIAL_OK;
}

static void on_frame(uint64_t generation, const avic_mstp_frame *frame, void *context)
{
    (void)context;
    callback_calls++;
    callback_generation = generation;
    callback_type = frame->type;
}

static int check(const char *name, int ok)
{
    if (!ok) fprintf(stderr, "%s: failed\n", name);
    return ok;
}

static avic_mstp_config make_config(void)
{
    avic_mstp_config config;
    memset(&config, 0, sizeof(config));
    (void)strcpy(config.serial_port, "supervisor:serial0");
    config.baud_rate = 38400u;
    config.node_role = AVIC_MSTP_NODE_MASTER;
    config.station_mac = 5u;
    config.remote_station_mac = 10u;
    config.max_master = 127u;
    config.max_info_frames = 4u;
    config.data_bits = 8u;
    config.stop_bits = 1u;
    config.parity = 'N';
    config.direction_control = AVIC_MSTP_DIRECTION_NONE;
    return config;
}

int main(void)
{
    const avic_mstp_platform_io io = {fake_configure, fake_read, fake_send};
    avic_mstp_platform_service service;
    avic_mstp_config config = make_config();
    avic_mstp_frame frame = {
        AVIC_MSTP_FRAME_TOKEN, 5u, 9u, 0u, NULL
    };
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    size_t wire_length = 0u;
    size_t consumed = 0u;

    memset(&fake, 0, sizeof(fake));
    callback_calls = 0u;
    fake.configure_result = AVIC_MSTP_SERIAL_OK;
    fake.read_result = AVIC_MSTP_SERIAL_OK;
    fake.send_result = AVIC_MSTP_SERIAL_OK;
    avic_mstp_platform_service_init(&service, &io, on_frame, NULL);

    if (!check("start_requires_generation",
        avic_mstp_platform_service_start(&service, 42, 0u, &config) ==
            AVIC_MSTP_SERIAL_INVALID_ARGUMENT &&
        fake.configure_calls == 0u)) return 1;
    if (!check("start_uses_supervisor_handle",
        avic_mstp_platform_service_start(&service, 42, 7u, &config) ==
            AVIC_MSTP_SERIAL_OK &&
        service.state == AVIC_MSTP_PLATFORM_RUNNING &&
        fake.configured_handle == 42 && fake.configure_calls == 1u)) return 1;
    if (!check("stale_generation_rejected",
        avic_mstp_platform_service_send_frame(&service, 6u, wire, 1u) ==
            AVIC_MSTP_SERIAL_INVALID_ARGUMENT &&
        fake.send_calls == 0u)) return 1;

    if (!check("encode_test_frame",
        avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length) ==
            AVIC_MSTP_FRAME_OK)) return 1;
    if (!check("send_frame_uses_leased_handle",
        avic_mstp_platform_service_send_frame(&service, 7u, wire, wire_length) ==
            AVIC_MSTP_SERIAL_OK &&
        fake.send_calls == 1u && fake.tx_length == wire_length &&
        memcmp(fake.tx, wire, wire_length) == 0)) return 1;

    memcpy(fake.rx, wire, wire_length);
    fake.rx_length = wire_length;
    if (!check("poll_rx_delivers_generation_fenced_frame",
        avic_mstp_platform_service_poll_rx(&service, 7u, &consumed) ==
            AVIC_MSTP_SERIAL_OK &&
        consumed == wire_length && callback_calls == 1u &&
        callback_generation == 7u && callback_type == AVIC_MSTP_FRAME_TOKEN)) return 1;

    config.baud_rate = 76800u;
    if (!check("same_port_reconfigure",
        avic_mstp_platform_service_reconfigure(&service, 7u, &config) ==
            AVIC_MSTP_SERIAL_OK &&
        fake.configure_calls == 2u)) return 1;
    (void)strcpy(config.serial_port, "supervisor:serial1");
    if (!check("port_change_requires_restart",
        avic_mstp_platform_service_reconfigure(&service, 7u, &config) ==
            AVIC_MSTP_SERIAL_INVALID_ARGUMENT &&
        fake.configure_calls == 2u)) return 1;

    if (!check("stop_invalidates_session_without_closing_handle",
        avic_mstp_platform_service_stop(&service, 7u) == AVIC_MSTP_SERIAL_OK &&
        service.state == AVIC_MSTP_PLATFORM_STOPPED &&
        service.inherited_handle == (intptr_t)-1)) return 1;
    config = make_config();
    if (!check("restart_keeps_registered_callback",
        avic_mstp_platform_service_start(&service, 43, 8u, &config) ==
            AVIC_MSTP_SERIAL_OK)) return 1;
    memcpy(fake.rx, wire, wire_length);
    fake.rx_length = wire_length;
    if (!check("new_generation_receives_after_restart",
        avic_mstp_platform_service_poll_rx(&service, 8u, &consumed) ==
            AVIC_MSTP_SERIAL_OK &&
        callback_calls == 2u && callback_generation == 8u)) return 1;

    fake.send_result = AVIC_MSTP_SERIAL_IO_FAILED;
    if (!check("tx_io_failure_faults_service",
        avic_mstp_platform_service_send_frame(&service, 8u, wire, wire_length) ==
            AVIC_MSTP_SERIAL_IO_FAILED &&
        service.state == AVIC_MSTP_PLATFORM_FAULTED &&
        service.io_errors == 1u)) return 1;
    if (!check("faulted_session_can_be_stopped",
        avic_mstp_platform_service_stop(&service, 8u) == AVIC_MSTP_SERIAL_OK &&
        service.state == AVIC_MSTP_PLATFORM_STOPPED)) return 1;

    puts("bacnet_mstp_platform_service_tests=passed");
    return 0;
}
