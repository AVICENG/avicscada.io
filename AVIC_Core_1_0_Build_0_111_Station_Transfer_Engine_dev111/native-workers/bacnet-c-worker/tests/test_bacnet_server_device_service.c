#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacstr.h"
#include "bacnet/dcc.h"
#include "bacnet/rd.h"

#define CHECK(condition) do { if (!(condition)) abort(); } while (0)

static void test_dcc_round_trip_preserves_duration_mode_and_password(void)
{
    uint8_t apdu[256];
    size_t encoded;
    int decoded;
    uint16_t duration = 0;
    BACNET_COMMUNICATION_ENABLE_DISABLE mode = COMMUNICATION_ENABLE;
    BACNET_CHARACTER_STRING password = { 0 };
    BACNET_CHARACTER_STRING decoded_password = { 0 };

    CHECK(characterstring_init_ansi(&password, "operator-secret"));
    encoded = dcc_service_request_encode(apdu, sizeof(apdu), 17,
        COMMUNICATION_DISABLE_INITIATION, &password);
    CHECK(encoded > 0);
    memset(&decoded_password, 0, sizeof(decoded_password));
    decoded = dcc_decode_service_request(apdu, (unsigned)encoded,
        &duration, &mode, &decoded_password);
    CHECK(decoded > 0);
    CHECK(duration == 17);
    CHECK(mode == COMMUNICATION_DISABLE_INITIATION);
    CHECK(characterstring_length(&decoded_password) == 15);
    CHECK(memcmp(characterstring_value(&decoded_password),
        "operator-secret", 15) == 0);
}

static void test_reinitialize_round_trip_preserves_backup_restore_operation(void)
{
    uint8_t apdu[256];
    size_t encoded;
    int decoded;
    BACNET_REINITIALIZED_STATE operation = BACNET_REINIT_IDLE;
    BACNET_CHARACTER_STRING password = { 0 };
    BACNET_CHARACTER_STRING decoded_password = { 0 };

    CHECK(characterstring_init_ansi(&password, "backup-secret"));
    encoded = reinitialize_device_request_encode(apdu, sizeof(apdu),
        BACNET_REINIT_STARTRESTORE, &password);
    CHECK(encoded > 0);
    memset(&decoded_password, 0, sizeof(decoded_password));
    decoded = rd_decode_service_request(apdu, (unsigned)encoded,
        &operation, &decoded_password);
    CHECK(decoded > 0);
    CHECK(operation == BACNET_REINIT_STARTRESTORE);
    CHECK(characterstring_length(&decoded_password) == 13);
    CHECK(memcmp(characterstring_value(&decoded_password),
        "backup-secret", 13) == 0);
}

static void test_activate_changes_is_a_distinct_reinitialize_operation(void)
{
    uint8_t apdu[64];
    size_t encoded;
    int decoded;
    BACNET_REINITIALIZED_STATE operation = BACNET_REINIT_IDLE;
    BACNET_CHARACTER_STRING password = { 0 };

    CHECK(characterstring_init_ansi(&password, ""));
    encoded = reinitialize_device_request_encode(apdu, sizeof(apdu),
        BACNET_REINIT_ACTIVATE_CHANGES, &password);
    CHECK(encoded > 0);
    decoded = rd_decode_service_request(apdu, (unsigned)encoded,
        &operation, &password);
    CHECK(decoded > 0);
    CHECK(operation == BACNET_REINIT_ACTIVATE_CHANGES);
}


static void test_dcc_stack_mirror_blocks_and_reenables_initiation(void)
{
    CHECK(dcc_set_status_duration(COMMUNICATION_DISABLE_INITIATION, 0));
    CHECK(dcc_communication_initiation_disabled());
    CHECK(!dcc_communication_disabled());

    CHECK(dcc_set_status_duration(COMMUNICATION_DISABLE, 0));
    CHECK(dcc_communication_disabled());

    CHECK(dcc_set_status_duration(COMMUNICATION_ENABLE, 0));
    CHECK(!dcc_communication_disabled());
    CHECK(!dcc_communication_initiation_disabled());

    CHECK(dcc_set_status_duration(COMMUNICATION_DISABLE_INITIATION, 1));
    CHECK(dcc_communication_initiation_disabled());
    dcc_timer_seconds(60);
    CHECK(!dcc_communication_initiation_disabled());
}

int main(void)
{
    test_dcc_round_trip_preserves_duration_mode_and_password();
    test_reinitialize_round_trip_preserves_backup_restore_operation();
    test_activate_changes_is_a_distinct_reinitialize_operation();
    test_dcc_stack_mirror_blocks_and_reenables_initiation();
    return 0;
}
