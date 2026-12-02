#include "mstp_config.h"

#include <stddef.h>
#include <string.h>

static int supported_baud(uint32_t baud)
{
    switch (baud) {
    case 9600u:
    case 19200u:
    case 38400u:
    case 57600u:
    case 76800u:
    case 115200u:
        return 1;
    default:
        return 0;
    }
}

static int valid_serial_path(const char *path)
{
    size_t length = 0u;
    if (!path || path[0] == '\0') {
        return 0;
    }
    while (path[length] != '\0') {
        unsigned char ch = (unsigned char)path[length];
        if (ch < 0x20u || ch == 0x7fu) {
            return 0;
        }
        ++length;
        if (length >= AVIC_MSTP_SERIAL_PATH_CAPACITY) {
            return 0;
        }
    }
    return length > 0u;
}

avic_mstp_config_status avic_mstp_config_validate(const avic_mstp_config *config)
{
    if (!config) {
        return AVIC_MSTP_CONFIG_NULL;
    }
    if (config->serial_port[0] == '\0') {
        return AVIC_MSTP_CONFIG_EMPTY_SERIAL_PATH;
    }
    if (memchr(config->serial_port, '\0', sizeof(config->serial_port)) == NULL) {
        return AVIC_MSTP_CONFIG_SERIAL_PATH_TOO_LONG;
    }
    if (!valid_serial_path(config->serial_port)) {
        return AVIC_MSTP_CONFIG_SERIAL_PATH_INVALID;
    }
    if (!supported_baud(config->baud_rate)) {
        return AVIC_MSTP_CONFIG_UNSUPPORTED_BAUD;
    }
    if (config->node_role == AVIC_MSTP_NODE_MASTER) {
        if (config->station_mac > 127u) {
            return AVIC_MSTP_CONFIG_INVALID_STATION_MAC;
        }
    } else if (config->node_role == AVIC_MSTP_NODE_SLAVE) {
        if (config->station_mac < 128u || config->station_mac > 254u) {
            return AVIC_MSTP_CONFIG_INVALID_STATION_MAC;
        }
    } else {
        return AVIC_MSTP_CONFIG_INVALID_NODE_ROLE;
    }
    if (config->max_master == 0u || config->max_master > 127u) {
        return AVIC_MSTP_CONFIG_INVALID_MAX_MASTER;
    }
    if (config->node_role == AVIC_MSTP_NODE_MASTER &&
        config->station_mac > config->max_master) {
        return AVIC_MSTP_CONFIG_STATION_ABOVE_MAX_MASTER;
    }
    if (config->node_role == AVIC_MSTP_NODE_MASTER &&
        config->remote_station_mac > config->max_master) {
        return AVIC_MSTP_CONFIG_REMOTE_ABOVE_MAX_MASTER;
    }
    if (config->max_info_frames == 0u) {
        return AVIC_MSTP_CONFIG_INVALID_MAX_INFO_FRAMES;
    }
    if (config->data_bits != 8u) {
        return AVIC_MSTP_CONFIG_INVALID_DATA_BITS;
    }
    /* BACnet MS/TP UART framing is fixed at 8 data bits, no parity, 1 stop bit. */
    if (config->stop_bits != 1u) {
        return AVIC_MSTP_CONFIG_INVALID_STOP_BITS;
    }
    if (config->parity != 'N') {
        return AVIC_MSTP_CONFIG_INVALID_PARITY;
    }
    if (config->direction_control < AVIC_MSTP_DIRECTION_NONE ||
        config->direction_control > AVIC_MSTP_DIRECTION_KERNEL_RS485) {
        return AVIC_MSTP_CONFIG_INVALID_DIRECTION_CONTROL;
    }
    return AVIC_MSTP_CONFIG_OK;
}

const char *avic_mstp_config_status_string(avic_mstp_config_status status)
{
    switch (status) {
    case AVIC_MSTP_CONFIG_OK: return "ok";
    case AVIC_MSTP_CONFIG_NULL: return "null_config";
    case AVIC_MSTP_CONFIG_EMPTY_SERIAL_PATH: return "empty_serial_path";
    case AVIC_MSTP_CONFIG_SERIAL_PATH_TOO_LONG: return "serial_path_too_long";
    case AVIC_MSTP_CONFIG_SERIAL_PATH_INVALID: return "serial_path_invalid";
    case AVIC_MSTP_CONFIG_UNSUPPORTED_BAUD: return "unsupported_baud";
    case AVIC_MSTP_CONFIG_INVALID_STATION_MAC: return "invalid_station_mac";
    case AVIC_MSTP_CONFIG_INVALID_NODE_ROLE: return "invalid_node_role";
    case AVIC_MSTP_CONFIG_INVALID_MAX_MASTER: return "invalid_max_master";
    case AVIC_MSTP_CONFIG_STATION_ABOVE_MAX_MASTER: return "station_above_max_master";
    case AVIC_MSTP_CONFIG_REMOTE_ABOVE_MAX_MASTER: return "remote_station_above_max_master";
    case AVIC_MSTP_CONFIG_INVALID_MAX_INFO_FRAMES: return "invalid_max_info_frames";
    case AVIC_MSTP_CONFIG_INVALID_DATA_BITS: return "invalid_data_bits";
    case AVIC_MSTP_CONFIG_INVALID_STOP_BITS: return "invalid_stop_bits";
    case AVIC_MSTP_CONFIG_INVALID_PARITY: return "invalid_parity";
    case AVIC_MSTP_CONFIG_INVALID_DIRECTION_CONTROL: return "invalid_direction_control";
    default: return "unknown_config_status";
    }
}
