#ifndef AVIC_SERIAL_RTU_H
#define AVIC_SERIAL_RTU_H
#include <stdint.h>
typedef struct avic_serial_rtu avic_serial_rtu;
int avic_serial_rtu_open_inherited(
    avic_serial_rtu **out, int baud, char parity, int data_bits,
    int stop_bits, int timeout_ms, const char *rts_mode);
int avic_serial_rtu_read(
    avic_serial_rtu *serial, uint8_t unit_id, uint8_t function,
    uint16_t address, uint16_t count, uint8_t *bits, uint16_t *registers);
void avic_serial_rtu_close(avic_serial_rtu **serial);
#endif
