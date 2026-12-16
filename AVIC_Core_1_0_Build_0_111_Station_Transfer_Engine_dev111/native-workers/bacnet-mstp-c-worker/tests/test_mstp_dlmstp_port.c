#include "mstp_dlmstp_port.h"

#include <stdio.h>
#include <string.h>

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
    return 0;
}
