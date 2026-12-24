#include "mstp_dlmstp_port.h"

/* bacnet-stack calls this public datalink cleanup hook. Keep the compatibility
 * symbol in its own archive object so static linkers can pull it even when a
 * consumer does not otherwise reference the MSTP adapter API. */
void dlmstp_cleanup(void)
{
    avic_mstp_dlmstp_port_cleanup();
}
