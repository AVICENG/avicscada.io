#include "mstp_config.h"

#include <stdio.h>
#include <string.h>

static unsigned checks;

static int expect_status(const char *name, const avic_mstp_config *config,
                         avic_mstp_config_status expected)
{
    avic_mstp_config_status actual = avic_mstp_config_validate(config);
    ++checks;
    if (actual != expected) {
        fprintf(stderr, "%s: expected %s, got %s\n", name,
                avic_mstp_config_status_string(expected),
                avic_mstp_config_status_string(actual));
        return 0;
    }
    return 1;
}

static avic_mstp_config valid_config(void)
{
    avic_mstp_config config;
    memset(&config, 0, sizeof(config));
    memcpy(config.serial_port, "/dev/ttyUSB0", sizeof("/dev/ttyUSB0"));
    config.baud_rate = 38400u;
    config.node_role = AVIC_MSTP_NODE_MASTER;
    config.station_mac = 10u;
    config.remote_station_mac = 20u;
    config.max_master = 127u;
    config.max_info_frames = 1u;
    config.data_bits = 8u;
    config.stop_bits = 1u;
    config.parity = 'N';
    config.direction_control = AVIC_MSTP_DIRECTION_KERNEL_RS485;
    return config;
}

int main(void)
{
    avic_mstp_config config = valid_config();
    if (!expect_status("valid_linux_path", &config, AVIC_MSTP_CONFIG_OK)) return 1;

    memcpy(config.serial_port, "COM12", sizeof("COM12"));
    if (!expect_status("valid_windows_com", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    if (!expect_status("null_config", NULL, AVIC_MSTP_CONFIG_NULL)) return 1;

    config = valid_config(); config.serial_port[0] = '\0';
    if (!expect_status("empty_path", &config, AVIC_MSTP_CONFIG_EMPTY_SERIAL_PATH)) return 1;
    config = valid_config(); memset(config.serial_port, 'A', sizeof(config.serial_port));
    if (!expect_status("unterminated_path", &config, AVIC_MSTP_CONFIG_SERIAL_PATH_TOO_LONG)) return 1;
    config = valid_config(); config.serial_port[2] = '\n';
    if (!expect_status("control_character_path", &config, AVIC_MSTP_CONFIG_SERIAL_PATH_INVALID)) return 1;

    config = valid_config(); config.baud_rate = 230400u;
    if (!expect_status("unsupported_baud", &config, AVIC_MSTP_CONFIG_UNSUPPORTED_BAUD)) return 1;
    config = valid_config(); config.station_mac = 128u;
    if (!expect_status("master_mac_range", &config, AVIC_MSTP_CONFIG_INVALID_STATION_MAC)) return 1;
    config = valid_config(); config.station_mac = 127u; config.remote_station_mac = 127u; config.max_master = 127u;
    if (!expect_status("master_mac_upper_boundary", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config = valid_config(); config.remote_station_mac = 127u; config.max_master = 126u;
    if (!expect_status("remote_master_above_max_master", &config, AVIC_MSTP_CONFIG_REMOTE_ABOVE_MAX_MASTER)) return 1;
    config = valid_config(); config.remote_station_mac = 64u; config.max_master = 64u;
    if (!expect_status("remote_master_at_max_master", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config = valid_config(); config.station_mac = 1u; config.remote_station_mac = 0u; config.max_master = 1u;
    if (!expect_status("remote_master_zero_boundary", &config, AVIC_MSTP_CONFIG_OK)) return 1;

    config = valid_config(); config.node_role = AVIC_MSTP_NODE_SLAVE; config.station_mac = 128u;
    if (!expect_status("slave_mac_lower_boundary", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config.station_mac = 254u;
    if (!expect_status("slave_mac_upper_boundary", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config.station_mac = 255u;
    if (!expect_status("broadcast_mac_rejected", &config, AVIC_MSTP_CONFIG_INVALID_STATION_MAC)) return 1;
    config = valid_config(); config.node_role = (avic_mstp_node_role)9;
    if (!expect_status("invalid_node_role", &config, AVIC_MSTP_CONFIG_INVALID_NODE_ROLE)) return 1;
    config = valid_config(); config.max_master = 0u;
    if (!expect_status("zero_max_master", &config, AVIC_MSTP_CONFIG_INVALID_MAX_MASTER)) return 1;
    config = valid_config(); config.max_master = 128u;
    if (!expect_status("max_master_range", &config, AVIC_MSTP_CONFIG_INVALID_MAX_MASTER)) return 1;
    config = valid_config(); config.station_mac = 20u; config.max_master = 19u;
    if (!expect_status("station_above_max_master", &config, AVIC_MSTP_CONFIG_STATION_ABOVE_MAX_MASTER)) return 1;
    config = valid_config(); config.max_info_frames = 0u;
    if (!expect_status("zero_max_info_frames", &config, AVIC_MSTP_CONFIG_INVALID_MAX_INFO_FRAMES)) return 1;
    config = valid_config(); config.data_bits = 7u;
    if (!expect_status("data_bits", &config, AVIC_MSTP_CONFIG_INVALID_DATA_BITS)) return 1;
    config = valid_config(); config.stop_bits = 2u;
    if (!expect_status("ms_tp_requires_one_stop_bit", &config, AVIC_MSTP_CONFIG_INVALID_STOP_BITS)) return 1;
    config = valid_config(); config.parity = 'E';
    if (!expect_status("ms_tp_requires_no_parity", &config, AVIC_MSTP_CONFIG_INVALID_PARITY)) return 1;
    config = valid_config(); config.parity = 'O';
    if (!expect_status("ms_tp_rejects_odd_parity", &config, AVIC_MSTP_CONFIG_INVALID_PARITY)) return 1;
    config = valid_config(); config.direction_control = (avic_mstp_direction_control)99;
    if (!expect_status("direction_control", &config, AVIC_MSTP_CONFIG_INVALID_DIRECTION_CONTROL)) return 1;

    config = valid_config(); config.baud_rate = 9600u;
    if (!expect_status("baud_9600", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config.baud_rate = 19200u;
    if (!expect_status("baud_19200", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config.baud_rate = 57600u;
    if (!expect_status("baud_57600", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config.baud_rate = 76800u;
    if (!expect_status("baud_76800", &config, AVIC_MSTP_CONFIG_OK)) return 1;
    config.baud_rate = 115200u;
    if (!expect_status("baud_115200", &config, AVIC_MSTP_CONFIG_OK)) return 1;

    printf("bacnet_mstp_config_tests=passed checks=%u\n", checks);
    return 0;
}
