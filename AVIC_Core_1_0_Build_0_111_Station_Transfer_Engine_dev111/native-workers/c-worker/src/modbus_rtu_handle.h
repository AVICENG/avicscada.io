#ifndef AVIC_MODBUS_RTU_HANDLE_H
#define AVIC_MODBUS_RTU_HANDLE_H

#include <stdint.h>

typedef struct {
#ifdef _WIN32
    void *handle;
#else
    int fd;
#endif
    int configured;
    int baud_rate;
    char parity;
    int data_bits;
    int stop_bits;
    int timeout_ms;
    char rts_mode[8];
} avic_rtu_handle_t;

int avic_rtu_handle_open(avic_rtu_handle_t *serial, int baud_rate, char parity,
                         int data_bits, int stop_bits, int timeout_ms,
                         const char *rts_mode);
int avic_rtu_read(avic_rtu_handle_t *serial, int unit_id, int function,
                  int address, int count, uint16_t *registers,
                  uint8_t *bits, char *error, unsigned long error_size);
void avic_rtu_handle_close(avic_rtu_handle_t *serial);

#endif
