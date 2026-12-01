#ifndef AVIC_MSTP_CONFIG_H
#define AVIC_MSTP_CONFIG_H

#include <stdint.h>

#define AVIC_MSTP_SERIAL_PATH_CAPACITY 256u

typedef enum avic_mstp_direction_control {
    AVIC_MSTP_DIRECTION_NONE = 0,
    AVIC_MSTP_DIRECTION_RTS_ACTIVE_HIGH,
    AVIC_MSTP_DIRECTION_RTS_ACTIVE_LOW,
    AVIC_MSTP_DIRECTION_KERNEL_RS485
} avic_mstp_direction_control;

typedef struct avic_mstp_config {
    char serial_port[AVIC_MSTP_SERIAL_PATH_CAPACITY];
    uint32_t baud_rate;
    uint8_t station_mac;
    uint8_t max_master;
    uint8_t max_info_frames;
    uint8_t data_bits;
    uint8_t stop_bits;
    char parity;
    avic_mstp_direction_control direction_control;
} avic_mstp_config;

typedef enum avic_mstp_config_status {
    AVIC_MSTP_CONFIG_OK = 0,
    AVIC_MSTP_CONFIG_NULL,
    AVIC_MSTP_CONFIG_EMPTY_SERIAL_PATH,
    AVIC_MSTP_CONFIG_SERIAL_PATH_TOO_LONG,
    AVIC_MSTP_CONFIG_SERIAL_PATH_INVALID,
    AVIC_MSTP_CONFIG_UNSUPPORTED_BAUD,
    AVIC_MSTP_CONFIG_INVALID_STATION_MAC,
    AVIC_MSTP_CONFIG_INVALID_MAX_MASTER,
    AVIC_MSTP_CONFIG_STATION_ABOVE_MAX_MASTER,
    AVIC_MSTP_CONFIG_INVALID_MAX_INFO_FRAMES,
    AVIC_MSTP_CONFIG_INVALID_DATA_BITS,
    AVIC_MSTP_CONFIG_INVALID_STOP_BITS,
    AVIC_MSTP_CONFIG_INVALID_PARITY,
    AVIC_MSTP_CONFIG_INVALID_DIRECTION_CONTROL
} avic_mstp_config_status;

avic_mstp_config_status avic_mstp_config_validate(const avic_mstp_config *config);
const char *avic_mstp_config_status_string(avic_mstp_config_status status);

#endif
