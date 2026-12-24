#include "bacnet/datalink/dlmstp.h"

/* bacnet-stack's generic single-thread dlmstp.c implementation owns no
 * OS thread, mutex, or serial descriptor. Each AVIC port releases its
 * selected session in avic_mstp_dlmstp_port_stop(); the Supervisor owns and
 * closes inherited serial handles. Keep this compatibility hook resource-free. */
void dlmstp_cleanup(void)
{
}
