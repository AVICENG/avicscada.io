#include <stdio.h>
#include <string.h>

int main(int argc, char **argv)
{
    if (argc == 2 && strcmp(argv[1], "--version") == 0) {
        puts("AVIC BACnet MS/TP C Worker 0.1.0-dev");
        return 0;
    }
    fputs("BACnet MS/TP Worker is not operational: complete MS/TP runtime/FSM integration, approved protocol license, Supervisor lifecycle admission, and Station Runtime Data Plane admission remain pending. The inherited-handle UART HAL is implemented but is not yet activated by the Worker runtime.\n",
          stderr);
    return 78;
}
