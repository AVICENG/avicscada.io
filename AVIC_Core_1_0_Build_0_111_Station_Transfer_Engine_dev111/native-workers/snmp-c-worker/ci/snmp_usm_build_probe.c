#include <stdio.h>

#include <net-snmp/net-snmp-config.h>
#include <net-snmp/net-snmp-includes.h>
#include <net-snmp/library/snmpusm.h>

int main(void)
{
    netsnmp_session session;
    snmp_sess_init(&session);
    session.version = SNMP_VERSION_3;
    session.securityLevel = SNMP_SEC_LEVEL_AUTHPRIV;

    const int auth_sha256 = usm_lookup_auth_type("SHA-256");
    const int privacy_aes128 = usm_lookup_priv_type("AES-128");
    if (auth_sha256 < 0 || privacy_aes128 <= 0) {
        fprintf(stderr, "Net-SNMP USM SHA-256/AES-128 is unavailable\n");
        return 2;
    }

    netsnmp_pdu *pdu = snmp_pdu_create(SNMP_MSG_GET);
    if (pdu == NULL) {
        fprintf(stderr, "Net-SNMP PDU allocation failed\n");
        return 3;
    }
    snmp_free_pdu(pdu);

    printf("netsnmp_usm_build_probe=passed auth=SHA-256 privacy=AES-128 security_level=authPriv\n");
    return 0;
}
