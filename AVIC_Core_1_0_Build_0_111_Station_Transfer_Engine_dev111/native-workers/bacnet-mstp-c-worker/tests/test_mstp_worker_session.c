#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_worker_session.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

int main(void)
{
    avic_mstp_worker_session session;
    avic_mstp_config config;
    memset(&session, 0, sizeof(session));
    memset(&config, 0, sizeof(config));

    assert(avic_mstp_worker_initialize(&session, 41u) == AVIC_MSTP_SESSION_OK);
    assert(session.state == AVIC_MSTP_SESSION_INITIALIZED);
    assert(avic_mstp_worker_start(&session, 41u) ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);
    assert(avic_mstp_worker_configure(&session, 42u, &config, 10u, 100u,
           NULL, NULL) == AVIC_MSTP_SESSION_STALE_GENERATION);
    assert(avic_mstp_worker_configure(&session, 41u, &config, 10u, 100u,
           NULL, NULL) == AVIC_MSTP_SESSION_CONFIG_REJECTED);
    assert(session.state == AVIC_MSTP_SESSION_INITIALIZED);
    assert(avic_mstp_worker_stop(&session, 41u,
           "not-a-lifecycle-attempt") ==
           AVIC_MSTP_SESSION_INVALID_STOP_ATTEMPT);
    assert(avic_mstp_worker_stop(&session, 42u,
           "01234567-89ab-cdef-0123-456789abcdef") ==
           AVIC_MSTP_SESSION_STALE_GENERATION);
    assert(avic_mstp_worker_stop(&session, 41u,
           "01234567-89ab-cdef-0123-456789abcdef") ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);

    puts("BACnet MS/TP worker session generation/fail-closed tests passed");
    return 0;
}
