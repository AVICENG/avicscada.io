#include <stdio.h>
#include <string.h>

int main(int argc, char **argv)
{
    if (argc == 2 && strcmp(argv[1], "--version") == 0) {
        puts("AVIC BACnet MS/TP C Worker 0.1.0-dev");
        return 0;
    }
    fputs("BACnet MS/TP Worker is not operational: approved FSM license, AVIC RS-485 HAL, Rust serial lease, Supervisor lifecycle, and Station Runtime Data Plane admission are not implemented.\n",
          stderr);
    return 78;
}
