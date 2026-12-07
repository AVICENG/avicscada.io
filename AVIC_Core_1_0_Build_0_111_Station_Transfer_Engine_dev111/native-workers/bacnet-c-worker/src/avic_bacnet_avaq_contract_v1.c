#include "avic_bacnet_avaq_contract_v1.h"

#include <ctype.h>
#include <limits.h>
#include <stddef.h>
#include <string.h>

static int valid_id_text(const char *s, size_t n) {
    if (!s || n == 0 || n > AVIC_BACNET_AVAQ_ID_MAX) return 0;
    for (size_t i = 0; i < n; ++i) {
        unsigned char ch = (unsigned char)s[i];
        if (ch < 0x21u || ch > 0x7eu) return 0;
    }
    return 1;
}
static int copy_string(json_t *o, const char *key, char *dst, size_t cap) {
    json_t *v = json_object_get(o, key);
    if (!json_is_string(v)) return 0;
    const char *s = json_string_value(v);
    size_t n = json_string_length(v);
    if (!valid_id_text(s, n) || n >= cap || strlen(s) != n) return 0;
    memcpy(dst, s, n);
    dst[n] = '\0';
    return 1;
}
static int get_u64(json_t *o, const char *key, uint64_t *out) {
    json_t *v = json_object_get(o, key);
    if (!json_is_integer(v) || json_integer_value(v) < 0) return 0;
    *out = (uint64_t)json_integer_value(v);
    return 1;
}
static int only_keys(json_t *o, const char *const *keys, size_t count) {
    if (!json_is_object(o)) return 0;
    const char *key; json_t *value;
    json_object_foreach(o, key, value) {
        (void)value;
        int found = 0;
        for (size_t i = 0; i < count; ++i)
            if (strcmp(key, keys[i]) == 0) { found = 1; break; }
        if (!found) return 0;
    }
    return 1;
}
int avic_bacnet_avaq_decode_read_request(
    const uint8_t *bytes, size_t length, avic_bacnet_avaq_read_request *out) {
    if (!bytes || !out || !length || length > 1024u * 1024u) return 0;
    json_error_t error;
    json_t *root = json_loadb((const char *)bytes, length, JSON_REJECT_DUPLICATES, &error);
    if (!json_is_object(root)) { if (root) json_decref(root); return 0; }
    static const char *const top_keys[] = {
        "contract","major_version","minor_version","station_id","artifact_id","generation",
        "worker_id","driver_instance_id","worker_epoch","worker_session_id","task_id",
        "dispatch_sequence","correlation_id","transport","operation","point_bindings",
        "issued_at_ns","deadline_ns","timeout_ms"
    };
    static const char *const operation_keys[] = {
        "kind","device_instance","object_type","object_instance","property_id","array_index"
    };
    static const char *const binding_keys[] = {"point_id","value_index","value_encoding"};
    memset(out, 0, sizeof(*out));
    json_int_t major, minor, timeout, value_index;
    uint64_t property = 0, object_instance = 0, device = 0, object_type = 0;
    json_t *operation = json_object_get(root, "operation");
    json_t *bindings = json_object_get(root, "point_bindings");
    json_t *transport = json_object_get(root, "transport");
    json_t *contract = json_object_get(root, "contract");
    json_t *array_index = NULL;
    int ok = only_keys(root, top_keys, sizeof(top_keys)/sizeof(top_keys[0])) &&
        json_is_string(contract) && strcmp(json_string_value(contract), "avic.worker.acquisition") == 0 &&
        json_is_integer(json_object_get(root,"major_version")) &&
        (major=json_integer_value(json_object_get(root,"major_version"))) == 1 &&
        json_is_integer(json_object_get(root,"minor_version")) &&
        (minor=json_integer_value(json_object_get(root,"minor_version"))) >= 0 && minor <= 0 &&
        json_is_string(transport) && strcmp(json_string_value(transport),"bacnet_ip") == 0 &&
        only_keys(operation, operation_keys, sizeof(operation_keys)/sizeof(operation_keys[0])) &&
        json_is_string(json_object_get(operation,"kind")) &&
        strcmp(json_string_value(json_object_get(operation,"kind")),"bacnet_read_property") == 0 &&
        json_is_array(bindings) && json_array_size(bindings) == 1 &&
        copy_string(root,"station_id",out->station_id,sizeof(out->station_id)) &&
        copy_string(root,"artifact_id",out->artifact_id,sizeof(out->artifact_id)) &&
        copy_string(root,"worker_id",out->worker_id,sizeof(out->worker_id)) &&
        copy_string(root,"driver_instance_id",out->driver_instance_id,sizeof(out->driver_instance_id)) &&
        copy_string(root,"worker_session_id",out->worker_session_id,sizeof(out->worker_session_id)) &&
        copy_string(root,"task_id",out->task_id,sizeof(out->task_id)) &&
        get_u64(root,"generation",&out->generation) && out->generation > 0 &&
        get_u64(root,"worker_epoch",&out->worker_epoch) && out->worker_epoch > 0 &&
        get_u64(root,"dispatch_sequence",&out->dispatch_sequence) && out->dispatch_sequence > 0 &&
        get_u64(root,"correlation_id",&out->correlation_id) && out->correlation_id > 0 &&
        get_u64(root,"issued_at_ns",&out->issued_at_ns) && out->issued_at_ns > 0 &&
        get_u64(root,"deadline_ns",&out->deadline_ns) && out->deadline_ns > out->issued_at_ns &&
        json_is_integer(json_object_get(root,"timeout_ms")) &&
        (timeout=json_integer_value(json_object_get(root,"timeout_ms"))) > 0 && timeout <= 60000 &&
        (uint64_t)timeout * 1000000u <= out->deadline_ns - out->issued_at_ns &&
        get_u64(operation,"device_instance",&device) && device <= 4194303u &&
        get_u64(operation,"object_type",&object_type) && object_type <= 1023u &&
        get_u64(operation,"object_instance",&object_instance) && object_instance <= 4194303u &&
        get_u64(operation,"property_id",&property) && property <= UINT32_MAX;
    if (!ok) { json_decref(root); return 0; }
    out->timeout_ms = (uint32_t)timeout;
    out->device_instance = (uint32_t)device;
    out->object_type = (uint16_t)object_type;
    out->object_instance = (uint32_t)object_instance;
    out->property_id = (uint32_t)property;
    array_index = json_object_get(operation,"array_index");
    if (array_index && !json_is_null(array_index)) {
        uint64_t index = 0;
        if (!get_u64(operation,"array_index",&index) || index > UINT32_MAX) {
            json_decref(root); return 0;
        }
        out->has_array_index = 1;
        out->array_index = (uint32_t)index;
    }
    json_t *binding = json_array_get(bindings,0);
    if (!only_keys(binding,binding_keys,sizeof(binding_keys)/sizeof(binding_keys[0])) ||
        !copy_string(binding,"point_id",out->point_id,sizeof(out->point_id)) ||
        !copy_string(binding,"value_encoding",out->value_encoding,sizeof(out->value_encoding)) ||
        !json_is_integer(json_object_get(binding,"value_index")) ||
        (value_index=json_integer_value(json_object_get(binding,"value_index"))) != 0) {
        json_decref(root); return 0;
    }
    json_decref(root);
    return 1;
}
json_t *avic_bacnet_avaq_build_read_result(
    const avic_bacnet_avaq_read_request *r, const json_t *value,
    const char *quality, uint64_t completed, const char *diagnostic) {
    if (!r || !value || !quality || completed < r->issued_at_ns ||
        completed > r->deadline_ns || completed > (uint64_t)INT64_MAX ||
        r->generation == 0 || r->generation > (uint64_t)INT64_MAX ||
        r->worker_epoch == 0 || r->worker_epoch > (uint64_t)INT64_MAX ||
        r->dispatch_sequence == 0 || r->dispatch_sequence > (uint64_t)INT64_MAX ||
        r->correlation_id == 0 || r->correlation_id > (uint64_t)INT64_MAX ||
        (strcmp(quality,"GOOD") && strcmp(quality,"UNCERTAIN") &&
         strcmp(quality,"BAD") && strcmp(quality,"COMM_LOST"))) return NULL;
    json_t *results = json_array();
    json_t *item = json_object();
    if (!results || !item ||
        json_object_set_new(item,"point_id",json_string(r->point_id)) != 0 ||
        json_object_set(item,"value",(json_t *)value) != 0 ||
        json_object_set_new(item,"quality",json_string(quality)) != 0 ||
        json_object_set_new(item,"source_timestamp_ns",json_null()) != 0 ||
        (diagnostic && json_object_set_new(item,"status_code",json_string(diagnostic)) != 0) ||
        json_array_append_new(results,item) != 0) {
        if (item) json_decref(item);
        if (results) json_decref(results);
        return NULL;
    }
    json_t *result = json_pack("{s:s,s:i,s:i,s:s,s:s,s:I,s:s,s:s,s:I,s:s,s:s,s:I,s:I,s:s,s:I,s:o}",
        "contract","avic.worker.acquisition","major_version",1,"minor_version",0,
        "station_id",r->station_id,"artifact_id",r->artifact_id,"generation",(json_int_t)r->generation,
        "worker_id",r->worker_id,"driver_instance_id",r->driver_instance_id,
        "worker_epoch",(json_int_t)r->worker_epoch,"worker_session_id",r->worker_session_id,
        "task_id",r->task_id,"dispatch_sequence",(json_int_t)r->dispatch_sequence,
        "correlation_id",(json_int_t)r->correlation_id,"outcome","SUCCESS",
        "completed_at_ns",(json_int_t)completed,"results",results);
    if (result && diagnostic) {
        if (json_object_set_new(result, "diagnostic_code", json_string(diagnostic)) != 0) {
            json_decref(result);
            return NULL;
        }
    }
    return result;
}
