#include "avic_bacnet_avaq_contract_v1.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static const char valid_request[] =
"{"
"\"contract\":\"avic.worker.acquisition\","
"\"major_version\":1,\"minor_version\":0,"
"\"station_id\":\"station-1\",\"artifact_id\":\"artifact-1\","
"\"generation\":7,\"worker_id\":\"worker-0001\","
"\"driver_instance_id\":\"bacnet-driver-1\","
"\"worker_epoch\":3,\"worker_session_id\":\"session-abc\","
"\"task_id\":\"task-42\",\"dispatch_sequence\":9,\"correlation_id\":1001,"
"\"transport\":\"bacnet_ip\","
"\"operation\":{"
"\"kind\":\"bacnet_read_property\",\"device_instance\":1001,"
"\"object_type\":2,\"object_instance\":4,\"property_id\":85,\"array_index\":null},"
"\"point_bindings\":[{\"point_id\":\"point-supply-temp\",\"value_index\":0,\"value_encoding\":\"bacnet.real\"}],"
"\"issued_at_ns\":1000000000,\"deadline_ns\":3000000000,\"timeout_ms\":1000"
"}";

int main(void) {
    avic_bacnet_avaq_read_request request;
    assert(avic_bacnet_avaq_decode_read_request(
        (const uint8_t *)valid_request, strlen(valid_request), &request));
    assert(request.device_instance == 1001);
    assert(request.object_type == 2);
    assert(request.object_instance == 4);
    assert(request.property_id == 85);
    assert(!request.has_array_index);
    assert(strcmp(request.point_id, "point-supply-temp") == 0);
    assert(request.generation == 7 && request.worker_epoch == 3);

    json_t *value = json_real(21.5);
    assert(value);
    json_t *result = avic_bacnet_avaq_build_read_result(
        &request, value, "GOOD", 2000000000u, NULL);
    assert(result);
    assert(strcmp(json_string_value(json_object_get(result,"contract")),
                  "avic.worker.acquisition") == 0);
    assert(strcmp(json_string_value(json_object_get(result,"outcome")),"SUCCESS") == 0);
    json_t *results = json_object_get(result,"results");
    assert(json_is_array(results) && json_array_size(results) == 1);
    json_t *item = json_array_get(results,0);
    assert(strcmp(json_string_value(json_object_get(item,"point_id")),
                  "point-supply-temp") == 0);
    assert(strcmp(json_string_value(json_object_get(item,"quality")),"GOOD") == 0);
    assert(json_real_value(json_object_get(item,"value")) == 21.5);
    assert(json_is_null(json_object_get(item,"source_timestamp_ns")));
    json_decref(result);
    assert(avic_bacnet_avaq_build_read_result(
        &request, value, "GOOD", UINT64_MAX, NULL) == NULL);
    avic_bacnet_avaq_read_request invalid_identity = request;
    invalid_identity.generation = UINT64_MAX;
    assert(avic_bacnet_avaq_build_read_result(
        &invalid_identity, value, "GOOD", 2000000000u, NULL) == NULL);
    json_decref(value);

    char modified[sizeof(valid_request) + 32];
    const char *needle = "\"transport\":\"bacnet_ip\"";
    const char *found = strstr(valid_request, needle);
    assert(found);
    size_t prefix = (size_t)(found - valid_request);
    memcpy(modified, valid_request, prefix);
    memcpy(modified + prefix, "\"transport\":\"bacnet_mstp\"", 25);
    strcpy(modified + prefix + 25, found + strlen(needle));
    assert(!avic_bacnet_avaq_decode_read_request(
        (const uint8_t *)modified, strlen(modified), &request));

    char unknown[sizeof(valid_request) + 32];
    strcpy(unknown, valid_request);
    size_t unknown_length = strlen(unknown);
    unknown[unknown_length - 1] = '\0';
    strcat(unknown, ",\"unexpected\":true}");
    assert(!avic_bacnet_avaq_decode_read_request(
        (const uint8_t *)unknown, strlen(unknown), &request));

    puts("BACnet AVAQ contract tests passed");
    return 0;
}
