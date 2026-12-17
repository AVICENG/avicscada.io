#define _POSIX_C_SOURCE 200809L
#include <jansson.h>
#include <stdint.h>
#include <limits.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#include <rpc.h>
#else
#include <uuid/uuid.h>
#endif

#include "bacnet/bacdef.h"
#include "bacnet/bacstr.h"
#include "bacnet/iam.h"
#include "value_codec.h"
#include "bacnet/bacapp.h"
#include "bacnet_schedule_wire.h"
#include "bacnet_rpm_plan.h"
#include "bacnet_object_type_metadata.h"
#include "telemetry_publisher.h"
#include "bacnet/rp.h"
#include "bacnet/rpm.h"
#include "bacnet/readrange.h"
#include "bacnet/datetime.h"
#include "bacnet/baclog.h"
#include "bacnet/apdu.h"
#include "bacnet/basic/binding/address.h"
#include "bacnet/basic/object/device.h"
#include "bacnet/basic/service/h_iam.h"
#include "bacnet/basic/service/s_whois.h"
#include "bacnet/basic/service/h_apdu.h"
#include "bacnet/basic/service/s_rp.h"
#include "bacnet/basic/service/s_rpm.h"
#include "bacnet/basic/service/s_readrange.h"
#include "bacnet/basic/tsm/tsm.h"
#include "bacnet/basic/sys/mstimer.h"
#include "bacnet/basic/npdu/h_npdu.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/datalink/dlenv.h"

#define MAX_FRAME (1024u * 1024u)
#define MAX_VALUE_BYTES 1024u
#define MAX_SCHEDULE_PROPERTY_BYTES 65536u

/* Protocol deadlines use a monotonic clock, never loop-count estimates or wall time. */
static int monotonic_milliseconds(uint64_t *value) {
    if (!value) return 0;
#ifdef _WIN32
    *value = (uint64_t)GetTickCount64();
    return 1;
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0;
    *value = (uint64_t)now.tv_sec * 1000u + (uint64_t)now.tv_nsec / 1000000u;
    return 1;
#endif
}

typedef struct {
    char installation_id[129], project_id[129], station_id[129];
    char driver_instance_id[129], worker_id[37];
    uint64_t generation, incoming_sequence, outgoing_sequence;
    int initialized, supervisor_handshake, configured, started, stopping;
    avic_bacnet_telemetry_publisher *telemetry;
    char host[64];
    unsigned port, local_port, device_instance, timeout_ms;
} worker_t;

static BACNET_ADDRESS read_target;
static uint8_t read_invoke_id;
static int read_state;
static uint8_t read_data[MAX_SCHEDULE_PROPERTY_BYTES];
static unsigned read_data_length;
static unsigned read_error_class, read_error_code, read_abort_reason, read_reject_reason;
static uint32_t expected_object_type, expected_object_instance, expected_property_id, expected_array_index;
#define MAX_HISTORY_BYTES 65536u
static BACNET_ADDRESS history_target;
static uint8_t history_invoke_id;
static int history_state;
static uint8_t history_data[MAX_HISTORY_BYTES];
static unsigned history_data_length;
static BACNET_BIT_STRING history_result_flags;
static uint32_t history_first_sequence, history_item_count;
static uint32_t expected_history_object_type, expected_history_object_instance;
static uint32_t expected_history_item_limit, requested_history_first_sequence;
static int history_first_sequence_fallback;
static int expected_history_by_time;
static unsigned history_error_class, history_error_code, history_abort_reason, history_reject_reason;

#define BACNET_RPM_MAX_SPECS 4096u
#define BACNET_RPM_MAX_VALUES 8192u
typedef struct {
    uint32_t object_type, object_instance, property_id, array_index;
    int seen;
    json_t *record;
} rpm_expected_result_t;
static BACNET_ADDRESS rpm_target;
static uint8_t rpm_invoke_id;
static int rpm_state;
static uint32_t rpm_device_instance;
static rpm_expected_result_t rpm_expected[BACNET_RPM_MAX_VALUES];
static unsigned rpm_expected_count, rpm_result_count, rpm_next_expected_index;
static unsigned rpm_error_class, rpm_error_code, rpm_abort_reason, rpm_reject_reason;
static int rpm_last_state;
static unsigned rpm_last_error_class, rpm_last_error_code, rpm_last_abort_reason, rpm_last_reject_reason;
static int rpm_all_mode, rpm_all_saw_all;
static uint32_t rpm_all_object_type, rpm_all_object_instance;
static json_t *rpm_all_results;

#define BACNET_DISCOVERY_MAX 128u
typedef struct {
    uint32_t device_instance;
    unsigned max_apdu;
    int segmentation;
    uint16_t vendor_id;
    BACNET_ADDRESS source;
    int address_conflict;
} discovery_entry_t;
static discovery_entry_t discovery_entries[BACNET_DISCOVERY_MAX];
static unsigned discovery_count;
static unsigned discovery_limit;
static uint32_t discovery_low, discovery_high;
static int discovery_overflow;

static int same_bacnet_source(const BACNET_ADDRESS *a, const BACNET_ADDRESS *b) {
    if (!a || !b || a->len > MAX_MAC_LEN || b->len > MAX_MAC_LEN ||
        a->mac_len > MAX_MAC_LEN || b->mac_len > MAX_MAC_LEN) return 0;
    return a->net == b->net && a->len == b->len &&
        a->mac_len == b->mac_len &&
        memcmp(a->adr, b->adr, a->len) == 0 &&
        memcmp(a->mac, b->mac, a->mac_len) == 0;
}

static void discovery_i_am_handler(uint8_t *service_request, uint16_t service_len,
                                   BACNET_ADDRESS *src) {
    uint32_t device_instance = 0;
    unsigned max_apdu = 0;
    int segmentation = 0;
    uint16_t vendor_id = 0;
    if (!src || bacnet_iam_request_decode(service_request, service_len,
            &device_instance, &max_apdu, &segmentation, &vendor_id) <= 0 ||
        device_instance > BACNET_MAX_INSTANCE ||
        device_instance < discovery_low || device_instance > discovery_high ||
        src->len > MAX_MAC_LEN || src->mac_len > MAX_MAC_LEN) return;

    for (unsigned i = 0; i < discovery_count; ++i) {
        discovery_entry_t *entry = &discovery_entries[i];
        if (entry->device_instance != device_instance) continue;
        if (same_bacnet_source(&entry->source, src)) return;
        entry->address_conflict = 1;
    }
    if (discovery_count >= discovery_limit || discovery_count >= BACNET_DISCOVERY_MAX) {
        discovery_overflow = 1;
        return;
    }
    discovery_entry_t *entry = &discovery_entries[discovery_count++];
    memset(entry, 0, sizeof(*entry));
    entry->device_instance = device_instance;
    entry->max_apdu = max_apdu;
    entry->segmentation = segmentation;
    entry->vendor_id = vendor_id;
    entry->source = *src;
    for (unsigned i = 0; i + 1 < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == device_instance) {
            discovery_entries[i].address_conflict = 1;
            entry->address_conflict = 1;
        }
    }
}

static int read_exact(FILE *stream, uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fread(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return 1;
}
static int write_exact(FILE *stream, const uint8_t *buffer, size_t length) {
    size_t done = 0;
    while (done < length) {
        size_t n = fwrite(buffer + done, 1, length - done, stream);
        if (n == 0) return 0;
        done += n;
    }
    return fflush(stream) == 0;
}
static int read_frame(json_t **out) {
    uint8_t h[4];
    int first = fgetc(stdin);
    if (first == EOF) return feof(stdin) ? 0 : -1;
    h[0] = (uint8_t)first;
    if (!read_exact(stdin, h + 1, 3)) return -1;
    uint32_t n = ((uint32_t)h[0] << 24) | ((uint32_t)h[1] << 16) | ((uint32_t)h[2] << 8) | h[3];
    if (n == 0 || n > MAX_FRAME) return -1;
    char *body = (char *)malloc((size_t)n);
    if (!body) return -1;
    if (!read_exact(stdin, (uint8_t *)body, n)) { free(body); return -1; }
    json_error_t error;
    *out = json_loadb(body, n, JSON_REJECT_DUPLICATES, &error);
    free(body);
    return *out && json_is_object(*out) ? 1 : -1;
}
static int write_frame(json_t *value) {
    char *body = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
    if (!body) {
        fprintf(stderr, "BACnet C Worker: unable to serialize IPC response JSON\\n");
        return 0;
    }
    size_t n = strlen(body);
    if (!n || n > MAX_FRAME) {
        fprintf(stderr, "BACnet C Worker: IPC response frame size %zu is invalid\\n", n);
        free(body);
        return 0;
    }
    uint8_t h[4] = {(uint8_t)(n >> 24), (uint8_t)(n >> 16), (uint8_t)(n >> 8), (uint8_t)n};
    int ok = write_exact(stdout, h, 4) && write_exact(stdout, (const uint8_t *)body, n);
    free(body);
    return ok;
}
static int make_uuid(char out[37]) {
#ifdef _WIN32
    UUID id; RPC_CSTR value = NULL;
    RPC_STATUS status = UuidCreate(&id);
    if (status != RPC_S_OK && status != RPC_S_UUID_LOCAL_ONLY) return 0;
    if (UuidToStringA(&id, &value) != RPC_S_OK || !value) return 0;
    memcpy(out, value, 36); out[36] = 0; RpcStringFreeA(&value);
#else
    uuid_t id; uuid_generate_random(id); uuid_unparse_lower(id, out);
#endif
    return 1;
}
static const char *strval(json_t *o, const char *k) {
    json_t *v = json_object_get(o, k); return json_is_string(v) ? json_string_value(v) : NULL;
}
static int intval(json_t *o, const char *k, json_int_t *out) {
    json_t *v = json_object_get(o, k); if (!json_is_integer(v)) return 0;
    *out = json_integer_value(v); return 1;
}
static int copystr(char *dst, size_t cap, json_t *o, const char *key) {
    const char *s = strval(o, key); if (!s || !*s || strlen(s) >= cap) return 0;
    memcpy(dst, s, strlen(s) + 1); return 1;
}
static int uuid_ok(const char *s) {
    if (!s || strlen(s) != 36) return 0;
    for (int i=0;i<36;i++) {
        if (i==8||i==13||i==18||i==23) { if(s[i]!='-') return 0; }
        else if (!((s[i]>='0'&&s[i]<='9')||(s[i]>='a'&&s[i]<='f')||(s[i]>='A'&&s[i]<='F'))) return 0;
    }
    return 1;
}
static int secret_key(const char *key) {
    char k[96]; size_t n=0;
    for (const char *p=key; *p && n<sizeof(k)-1; ++p)
        if ((*p>='A'&&*p<='Z')||(*p>='a'&&*p<='z'))
            k[n++]=(char)((*p>='A'&&*p<='Z')?*p+32:*p);
    k[n]=0;
    return strstr(k,"password")||strstr(k,"secret")||strstr(k,"token")||
        strstr(k,"credential")||strstr(k,"privatekey")||strstr(k,"apikey");
}
static int has_secret(json_t *v) {
    if (json_is_object(v)) { const char *k; json_t *child;
        json_object_foreach(v,k,child) if(secret_key(k)||has_secret(child)) return 1;
    } else if(json_is_array(v)) { size_t i; json_t *child;
        json_array_foreach(v,i,child) if(has_secret(child)) return 1;
    }
    return 0;
}
static json_t *error_payload(const char *code,const char *message) {
    return json_pack("{s:s,s:s}","code",code,"message",message);
}
static int object_has_only_keys(json_t *object,
                               const char *const *allowed, size_t allowed_count) {
    if (!json_is_object(object)) return 0;
    const char *key;
    json_t *value;
    json_object_foreach(object, key, value) {
        (void)value;
        int found = 0;
        for (size_t i = 0; i < allowed_count; ++i) {
            if (strcmp(key, allowed[i]) == 0) { found = 1; break; }
        }
        if (!found) return 0;
    }
    return 1;
}

static int valid_bacnet_ip_config_keys(json_t *payload) {
    static const char *const allowed[] = {
        "protocol", "host", "port", "local_port", "device_instance", "timeout_ms",
        "data_plane", "point_bindings"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

/* Read requests are a narrow, versioned surface: reject unreviewed options. */
static int valid_bacnet_read_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance",
        "property_id", "array_index", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_bacnet_schedule_read_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance",
        "schedule_kind", "protocol_revision", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_point_object_enumeration_keys(json_t *payload) {
    static const char *const allowed[] = { "device_instance", "timeout_ms" };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_point_property_discovery_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_point_array_discovery_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance",
        "property_id", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int same_scope(worker_t *w,json_t *r) {
    json_int_t g;
    return copystr(w->installation_id,sizeof(w->installation_id),r,"installation_id") &&
      copystr(w->project_id,sizeof(w->project_id),r,"project_id") &&
      copystr(w->station_id,sizeof(w->station_id),r,"station_id") &&
      copystr(w->driver_instance_id,sizeof(w->driver_instance_id),r,"driver_instance_id") &&
      copystr(w->worker_id,sizeof(w->worker_id),r,"worker_id") && uuid_ok(w->worker_id) &&
      intval(r,"generation",&g) && g>0 && (w->generation=(uint64_t)g)>0;
}
static int scope_ok(worker_t *w,json_t *r) {
    json_int_t g; return intval(r,"generation",&g)&&g>0&&(uint64_t)g==w->generation &&
      strval(r,"installation_id")&&!strcmp(strval(r,"installation_id"),w->installation_id) &&
      strval(r,"project_id")&&!strcmp(strval(r,"project_id"),w->project_id) &&
      strval(r,"station_id")&&!strcmp(strval(r,"station_id"),w->station_id) &&
      strval(r,"driver_instance_id")&&!strcmp(strval(r,"driver_instance_id"),w->driver_instance_id) &&
      strval(r,"worker_id")&&!strcmp(strval(r,"worker_id"),w->worker_id);
}
static json_t *response(worker_t *w,json_t *request,const char *kind,json_t *payload) {
    json_t *r=json_deep_copy(request); char id[37];
    if(!r||!make_uuid(id)){if(r)json_decref(r);return NULL;}
    json_object_set_new(r,"message_id",json_string(id));
    json_object_set_new(r,"kind",json_string(kind));
    json_object_set_new(r,"sequence",json_integer((json_int_t)++w->outgoing_sequence));
    json_object_set_new(r,"correlation_id",json_deep_copy(json_object_get(request,"message_id")));
    json_object_set_new(r,"payload",payload); return r;
}
static int parse_ipv4(const char *s,unsigned port,BACNET_ADDRESS *a) {
    unsigned oct[4]={0}; const char *p=s;
    if(!s||!a||port<1||port>65535) return 0;
    for(unsigned i=0;i<4;i++){unsigned digits=0;
        while(*p>='0'&&*p<='9'){unsigned digit=(unsigned)(*p-'0');if(oct[i]>(255u-digit)/10u)return 0;oct[i]=oct[i]*10u+digit;p++;digits++;}
        if(!digits)return 0;
        if(i<3){if(*p!='.')return 0;p++;}else if(*p)return 0;
    }
    memset(a,0,sizeof(*a)); for(unsigned i=0;i<4;i++)a->mac[i]=(uint8_t)oct[i];
    a->mac[4]=(uint8_t)(port>>8);a->mac[5]=(uint8_t)port;a->mac_len=6;return 1;
}
static void ack_handler(uint8_t *bytes,uint16_t len,BACNET_ADDRESS *src,BACNET_CONFIRMED_SERVICE_ACK_DATA *meta) {
    BACNET_READ_PROPERTY_DATA d={0};
    if(!meta || !src || !address_match(&read_target,src) || meta->invoke_id!=read_invoke_id)return;
    int n=rp_ack_decode_service_request(bytes,len,&d);
    if(n != (int)len || !avic_bacnet_read_ack_matches(
           expected_object_type, expected_object_instance, expected_property_id, expected_array_index,
           (uint32_t)d.object_type, d.object_instance, (uint32_t)d.object_property, (uint32_t)d.array_index) ||
       d.application_data_len<=0 ||
       (unsigned)d.application_data_len>sizeof(read_data)){read_state=-1;return;}
    memcpy(read_data,d.application_data,(size_t)d.application_data_len);
    read_data_length=(unsigned)d.application_data_len;read_state=1;
}

static void history_ack_handler(
    uint8_t *bytes, uint16_t len, BACNET_ADDRESS *src,
    BACNET_CONFIRMED_SERVICE_ACK_DATA *meta)
{
    if (!meta || !src || !address_match(&history_target, src) ||
        meta->invoke_id != history_invoke_id || history_state != 0) return;
    BACNET_READ_RANGE_DATA decoded = { 0 };
    int consumed = rr_ack_decode_service_request(bytes, len, &decoded);
    if (consumed <= 0 || consumed != (int)len ||
        (uint32_t)decoded.object_type != expected_history_object_type ||
        decoded.object_instance != expected_history_object_instance ||
        decoded.object_property != PROP_LOG_BUFFER ||
        decoded.application_data_len < 0 ||
        (unsigned)decoded.application_data_len > sizeof(history_data) ||
        decoded.ItemCount > expected_history_item_limit ||
        (decoded.application_data_len > 0 && !decoded.application_data)) {
        history_state = -1;
        return;
    }
    history_data_length = (unsigned)decoded.application_data_len;
    if (history_data_length > 0u)
        memcpy(history_data, decoded.application_data, history_data_length);
    history_result_flags = decoded.ResultFlags;
    // BACnet ReadRange-ACK requires FirstSequenceNumber for non-empty
    // RR_BY_TIME responses. Falling back to the caller's sequence cursor
    // would silently relabel timestamp-selected records in the Rust archive.
    if (expected_history_by_time && decoded.ItemCount > 0u &&
        decoded.FirstSequence == 0u) {
        history_state = -1;
        return;
    }
    history_first_sequence_fallback = decoded.FirstSequence == 0u;
    history_first_sequence = history_first_sequence_fallback
        ? requested_history_first_sequence : decoded.FirstSequence;
    history_item_count = decoded.ItemCount;
    history_state = 1;
}

static void rpm_property_callback(uint32_t device_id, BACNET_READ_PROPERTY_DATA *data)
{
    if (!data || device_id != rpm_device_instance || rpm_state != 0) {
        rpm_state = -1;
        return;
    }
    if (rpm_all_mode) {
        if ((uint32_t)data->object_type != rpm_all_object_type ||
            data->object_instance != rpm_all_object_instance ||
            !rpm_all_results || rpm_result_count >= BACNET_RPM_MAX_VALUES) {
            rpm_state = -1;
            return;
        }
        uint32_t property_id = (uint32_t)data->object_property;
        if (property_id == (uint32_t)PROP_ALL) rpm_all_saw_all = 1;
        json_t *record = json_pack("{s:i,s:I,s:i,s:I,s:o}",
            "object_type", (int)rpm_all_object_type,
            "object_instance", (json_int_t)rpm_all_object_instance,
            "property_id", (int)property_id,
            "array_index", (json_int_t)data->array_index,
            "object", json_pack("{s:i,s:I}",
                "object_type", (int)rpm_all_object_type,
                "object_instance", (json_int_t)rpm_all_object_instance));
        if (!record) {
            rpm_state = -1;
            return;
        }
        if (data->error_class == ERROR_CLASS_PROPERTY &&
            data->error_code == ERROR_CODE_SUCCESS &&
            data->application_data && data->application_data_len > 0) {
            json_t *value = avic_bacnet_decode_application_value_or_sequence(
                data->application_data, (size_t)data->application_data_len);
            if (value) {
                json_object_set_new(record, "typed_value", value);
                json_object_set_new(record, "status", json_string("success"));
            } else {
                json_object_set_new(record, "status", json_string("decode_error"));
            }
        } else {
            json_object_set_new(record, "status", json_string("property_error"));
            json_object_set_new(record, "error_class",
                json_integer((json_int_t)data->error_class));
            json_object_set_new(record, "error_code",
                json_integer((json_int_t)data->error_code));
        }
        if (json_array_append(rpm_all_results, record) != 0) {
            json_decref(record);
            rpm_state = -1;
            return;
        }
        json_decref(record);
        rpm_result_count++;
        return;
    }
    if (rpm_next_expected_index >= rpm_expected_count) {
        rpm_state = -1;
        return;
    }
    rpm_expected_result_t *match = &rpm_expected[rpm_next_expected_index];
    if (match->object_type != (uint32_t)data->object_type ||
        match->object_instance != data->object_instance ||
        match->property_id != (uint32_t)data->object_property ||
        match->array_index != (uint32_t)data->array_index || match->seen) {
        /* Niagara rejects any object/property result that is out of spec order. */
        rpm_state = -1;
        return;
    }
    json_t *record = json_pack("{s:i,s:I,s:i,s:I,s:o}",
        "object_type", (int)match->object_type,
        "object_instance", (json_int_t)match->object_instance,
        "property_id", (int)match->property_id,
        "array_index", (json_int_t)match->array_index,
        "object", json_pack("{s:i,s:I}",
            "object_type", (int)match->object_type,
            "object_instance", (json_int_t)match->object_instance));
    if (!record) {
        rpm_state = -1;
        return;
    }
    json_object_set_new(record, "application_data_length",
        json_integer(data->application_data_len > 0 ? data->application_data_len : 0));
    if (data->error_class == ERROR_CLASS_PROPERTY &&
        data->error_code == ERROR_CODE_SUCCESS &&
        data->application_data && data->application_data_len > 0) {
        json_t *value = avic_bacnet_decode_application_value_or_sequence(
            data->application_data, (size_t)data->application_data_len);
        if (!value || json_object_set_new(record, "typed_value", value) != 0) {
            if (value) json_decref(value);
            json_decref(record);
            rpm_state = -1;
            return;
        }
        json_object_set_new(record, "status", json_string("success"));
    } else {
        json_object_set_new(record, "status", json_string("property_error"));
        json_object_set_new(record, "error_class",
            json_integer((json_int_t)data->error_class));
        json_object_set_new(record, "error_code",
            json_integer((json_int_t)data->error_code));
    }
    match->record = record;
    match->seen = 1;
    rpm_result_count++;
    rpm_next_expected_index++;
}

static void rpm_ack_handler(uint8_t *bytes, uint16_t len, BACNET_ADDRESS *src,
                            BACNET_CONFIRMED_SERVICE_ACK_DATA *meta)
{
    if (!meta || !src || !address_match(&rpm_target, src) ||
        meta->invoke_id != rpm_invoke_id || rpm_state != 0) return;
    BACNET_READ_PROPERTY_DATA decoded = { 0 };
    rpm_ack_object_property_process(bytes, len, rpm_device_instance,
        &decoded, rpm_property_callback);
    if (rpm_state == 0) {
        if (rpm_all_mode)
            rpm_state = rpm_result_count > 0u ? 1 : -1;
        else
            rpm_state = rpm_result_count == rpm_expected_count ? 1 : -1;
    }
}

static void error_handler(BACNET_ADDRESS *src, uint8_t invoke,
                          BACNET_ERROR_CLASS c, BACNET_ERROR_CODE e)
{
    if (src && address_match(&read_target, src) && invoke == read_invoke_id) {
        read_error_class = (unsigned)c;
        read_error_code = (unsigned)e;
        read_state = -2;
    }
    if (src && address_match(&rpm_target, src) && invoke == rpm_invoke_id) {
        rpm_error_class = (unsigned)c;
        rpm_error_code = (unsigned)e;
        rpm_state = -2;
    }
    if (src && address_match(&history_target, src) &&
        invoke == history_invoke_id && history_state == 0) {
        history_error_class = (unsigned)c;
        history_error_code = (unsigned)e;
        history_state = -2;
    }
}

static void abort_handler(BACNET_ADDRESS *src, uint8_t invoke,
                          uint8_t reason, bool server)
{
    (void)server;
    if (src && address_match(&read_target, src) && invoke == read_invoke_id) {
        read_abort_reason = reason;
        read_state = -3;
    }
    if (src && address_match(&rpm_target, src) && invoke == rpm_invoke_id) {
        rpm_abort_reason = reason;
        rpm_state = -3;
    }
    if (src && address_match(&history_target, src) &&
        invoke == history_invoke_id && history_state == 0) {
        history_abort_reason = reason;
        history_state = -3;
    }
}

static void reject_handler(BACNET_ADDRESS *src, uint8_t invoke, uint8_t reason)
{
    if (src && address_match(&read_target, src) && invoke == read_invoke_id) {
        read_reject_reason = reason;
        read_state = -4;
    }
    if (src && address_match(&rpm_target, src) && invoke == rpm_invoke_id) {
        rpm_reject_reason = reason;
        rpm_state = -4;
    }
    if (src && address_match(&history_target, src) &&
        invoke == history_invoke_id && history_state == 0) {
        history_reject_reason = reason;
        history_state = -4;
    }
}
static int start_stack(worker_t *w) {
    char local_port[16], broadcast_port[16];
    snprintf(local_port, sizeof(local_port), "%u", w->local_port);
    snprintf(broadcast_port, sizeof(broadcast_port), "%u", w->port);
#ifdef _WIN32
    if (_putenv_s("BACNET_IP_PORT", local_port) != 0 ||
        _putenv_s("BACNET_IP_BROADCAST_PORT", broadcast_port) != 0) return 0;
#else
    if (setenv("BACNET_IP_PORT", local_port, 1) != 0 ||
        setenv("BACNET_IP_BROADCAST_PORT", broadcast_port, 1) != 0) return 0;
#endif
    Device_Set_Object_Instance_Number(BACNET_MAX_INSTANCE); Device_Init(NULL); address_init();
    apdu_set_unconfirmed_handler(SERVICE_UNCONFIRMED_I_AM,discovery_i_am_handler);
    apdu_set_confirmed_ack_handler(SERVICE_CONFIRMED_READ_PROPERTY,ack_handler);
    apdu_set_confirmed_ack_handler(SERVICE_CONFIRMED_READ_PROP_MULTIPLE,rpm_ack_handler);
    apdu_set_confirmed_ack_handler(SERVICE_CONFIRMED_READ_RANGE, history_ack_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_READ_PROPERTY,error_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_READ_PROP_MULTIPLE,error_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_READ_RANGE, error_handler);
    apdu_set_abort_handler(abort_handler); apdu_set_reject_handler(reject_handler);
    dlenv_init();
    BACNET_ADDRESS local_address = {0};
    datalink_get_my_address(&local_address);
    if (local_address.mac_len != 6u) {
        datalink_cleanup();
        return 0;
    }
    return 1;
}
static void stop_stack(worker_t *w) {
    (void)w; datalink_cleanup(); read_invoke_id=0; read_state=0; rpm_invoke_id=0; rpm_state=0; history_invoke_id=0; history_state=0;
}
static int valid_bacnet_discover_keys(json_t *payload) {
    static const char *const allowed[] = {
        "low_device_instance", "high_device_instance", "timeout_ms", "max_devices"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

/* Perform a ReadProperty and preserve raw application bytes separately from
 * value decoding. Niagara's Priority_Array check only tests whether the
 * property read succeeds; it does not require decoding the returned array. */
static int read_object_property_raw(
    const discovery_entry_t *entry,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    BACNET_ARRAY_INDEX array_index,
    unsigned timeout_ms,
    uint8_t *raw_output,
    size_t raw_capacity,
    size_t *raw_length)
{
    if (raw_length) *raw_length = 0u;
    if (!entry || !raw_output || !raw_length ||
        entry->device_instance > BACNET_MAX_INSTANCE ||
        entry->source.mac_len != 6u || timeout_ms < 100u || timeout_ms > 30000u) {
        return 0;
    }
    read_target = entry->source;
    read_state = 0;
    read_data_length = 0;
    read_invoke_id = 0;
    expected_object_type = object_type;
    expected_object_instance = object_instance;
    expected_property_id = property_id;
    expected_array_index = (uint32_t)array_index;
    read_error_class = read_error_code = read_abort_reason = read_reject_reason = 0;
    address_add(entry->device_instance,
        entry->max_apdu ? entry->max_apdu : MAX_APDU, &entry->source);
    address_set_device_TTL(entry->device_instance, 0u, true);
    read_invoke_id = Send_Read_Property_Request(
        entry->device_instance, (BACNET_OBJECT_TYPE)object_type, object_instance,
        (BACNET_PROPERTY_ID)property_id, array_index);
    if (!read_invoke_id) return 0;

    uint64_t start_ms = 0, previous_ms = 0, now_ms = 0;
    uint64_t maintenance_ms = 0;
    if (!monotonic_milliseconds(&start_ms)) {
        read_state = -6;
    } else {
        previous_ms = start_ms;
        while (read_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                read_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= (uint64_t)timeout_ms) break;
            uint64_t remaining = (uint64_t)timeout_ms - elapsed;
            uint16_t receive_timeout =
                (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = {0};
            uint8_t rx[MAX_MPDU] = {0};
            uint16_t received =
                datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0) npdu_handler(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                read_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds(
                (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                datalink_maintenance_timer(1u);
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(read_invoke_id) && read_state == 0) {
                read_state = -5;
            }
        }
    }
    int success = read_state == 1 && read_data_length > 0u &&
        read_data_length <= raw_capacity;
    if (success) {
        memcpy(raw_output, read_data, read_data_length);
        *raw_length = read_data_length;
    }
    if (read_invoke_id && !tsm_invoke_id_free(read_invoke_id)) {
        tsm_free_invoke_id(read_invoke_id);
    }
    read_invoke_id = 0;
    read_state = 0;
    return success;
}

static json_t *read_object_property(
    const discovery_entry_t *entry,
    uint32_t object_type,
    uint32_t object_instance,
    uint32_t property_id,
    BACNET_ARRAY_INDEX array_index,
    unsigned timeout_ms)
{
    uint8_t raw[MAX_VALUE_BYTES];
    size_t raw_length = 0u;
    if (!read_object_property_raw(entry, object_type, object_instance,
            property_id, array_index, timeout_ms,
            raw, sizeof(raw), &raw_length)) return NULL;
    return avic_bacnet_decode_application_value_or_sequence(raw, raw_length);
}

/* Niagara Device Manager reads properties from the remote Device object. */
static json_t *read_discovery_property(
    const discovery_entry_t *entry,
    uint32_t property_id,
    BACNET_ARRAY_INDEX array_index,
    unsigned timeout_ms)
{
    if (!entry) return NULL;
    return read_object_property(entry, OBJECT_DEVICE, entry->device_instance,
        property_id, array_index, timeout_ms);
}

/* RPM helper from the pinned BACnet Stack emits confirmed unsegmented
 * requests. Niagara first tries one segmented RPM; this worker currently
 * attempts one unsegmented request if it fits, then uses Niagara-sized groups.
 * Outgoing segmented-client transport remains an explicit parity gap. */


/* Exact BBacnetDiscoverJob.getDiscoveryPropIds() mapping from bacnet-wb.jar.
 * Every normal Learn object receives two properties: the type-specific one
 * below and Description (28). Unknown/default types use Present_Value (85). */
static void learn_discovery_property_ids(uint32_t object_type, uint32_t ids[2])
{
    switch (object_type) {
        case 8u:  ids[0] = 112u; break;
        case 9u:  ids[0] = 36u; break;
        case 10u: ids[0] = 42u; break;
        case 15u: ids[0] = 17u; break;
        case 16u: ids[0] = 92u; break;
        case 18u: ids[0] = 125u; break;
        case 20u:
        case 25u:
        case 27u: ids[0] = 141u; break;
        case 29u: ids[0] = 208u; break;
        default:  ids[0] = 85u; break;
    }
    ids[1] = 28u;
}

static unsigned adaptive_rpm_group_size(
    unsigned negotiated_max_apdu, const json_t *objects,
    unsigned first, unsigned count, int object_name_only)
{
    (void)objects;
    (void)first;
    (void)count;
    unsigned property_count = object_name_only ? 1u : 2u;
    unsigned divisor = property_count * 3u;
    unsigned available = negotiated_max_apdu > 3u
        ? negotiated_max_apdu - 3u : 1u;
    unsigned next = available / divisor;
    return next == 0u ? 1u : next;
}

/* Generic Niagara ReadAccessSpec builder. Normal Learn uses the exact
 * BBacnetDiscoverJob.getDiscoveryPropIds() two-property mapping; the first
 * Learn phase uses the same transport with Object_Name only. */
static json_t *read_object_values_rpm_group(
    const discovery_entry_t *entry, const json_t *objects,
    unsigned first, unsigned count, unsigned timeout_ms, int property_mode)
{
    size_t object_count = json_array_size(objects);
    if (!entry || !json_is_array(objects) || count == 0u ||
        (property_mode == 2 && count != 1u) ||
        count > BACNET_RPM_MAX_SPECS || first > object_count ||
        count > object_count - first || entry->max_apdu == 0u ||
        entry->max_apdu > UINT16_MAX) return NULL;

    unsigned *property_counts =
        (unsigned *)calloc(count, sizeof(*property_counts));
    if (!property_counts) return NULL;
    size_t total_values = 0u;
    int valid = 1;
    for (unsigned i = 0; i < count; ++i) {
        json_t *object = json_array_get((json_t *)objects, first + i);
        json_t *type = object ? json_object_get(object, "object_type") : NULL;
        json_t *instance = object ? json_object_get(object, "object_instance") : NULL;
        if (!json_is_integer(type) || !json_is_integer(instance) ||
            json_integer_value(type) < 0 ||
            json_integer_value(type) >= MAX_BACNET_OBJECT_TYPE ||
            json_integer_value(instance) < 0 ||
            json_integer_value(instance) > BACNET_MAX_INSTANCE) {
            valid = 0;
            break;
        }
        property_counts[i] = (property_mode == 1 || property_mode == 2 || property_mode == 3) ? 1u : 2u;
        total_values += property_counts[i];
        if (total_values > BACNET_RPM_MAX_VALUES) {
            valid = 0;
            break;
        }
    }
    if (!valid || total_values == 0u) {
        free(property_counts);
        return NULL;
    }

    BACNET_READ_ACCESS_DATA *access =
        (BACNET_READ_ACCESS_DATA *)calloc(count, sizeof(*access));
    BACNET_PROPERTY_REFERENCE *properties =
        (BACNET_PROPERTY_REFERENCE *)calloc(total_values, sizeof(*properties));
    if (!access || !properties) {
        free(access);
        free(properties);
        free(property_counts);
        return NULL;
    }
    for (unsigned i = 0; i < rpm_expected_count; ++i) {
        if (rpm_expected[i].record) json_decref(rpm_expected[i].record);
        memset(&rpm_expected[i], 0, sizeof(rpm_expected[i]));
    }
    rpm_all_mode = property_mode == 2;
    rpm_all_saw_all = 0;
    rpm_all_object_type = 0u;
    rpm_all_object_instance = 0u;
    if (rpm_all_results) { json_decref(rpm_all_results); rpm_all_results = NULL; }
    if (rpm_all_mode) {
        json_t *first_object = json_array_get((json_t *)objects, first);
        rpm_all_object_type = (uint32_t)json_integer_value(
            json_object_get(first_object, "object_type"));
        rpm_all_object_instance = (uint32_t)json_integer_value(
            json_object_get(first_object, "object_instance"));
        rpm_all_results = json_array();
        if (!rpm_all_results) {
            free(properties); free(access); free(property_counts);
            rpm_all_mode = 0;
            return NULL;
        }
    }
    rpm_expected_count = rpm_all_mode ? 0u : (unsigned)total_values;
    rpm_result_count = 0u;
    rpm_next_expected_index = 0u;
    rpm_state = 0;
    rpm_invoke_id = 0u;
    rpm_device_instance = entry->device_instance;
    rpm_target = entry->source;
    rpm_error_class = rpm_error_code = rpm_abort_reason = rpm_reject_reason = 0u;
    rpm_last_state = 0;
    rpm_last_error_class = rpm_last_error_code = rpm_last_abort_reason = rpm_last_reject_reason = 0u;

    size_t property_offset = 0u;
    unsigned expected_offset = 0u;
    for (unsigned i = 0; i < count; ++i) {
        json_t *object = json_array_get((json_t *)objects, first + i);
        uint32_t object_type =
            (uint32_t)json_integer_value(json_object_get(object, "object_type"));
        uint32_t object_instance =
            (uint32_t)json_integer_value(json_object_get(object, "object_instance"));
        access[i].object_type = (BACNET_OBJECT_TYPE)object_type;
        access[i].object_instance = object_instance;
        access[i].listOfProperties = &properties[property_offset];
        access[i].next = i + 1u < count ? &access[i + 1u] : NULL;

        uint32_t learn_property_ids[2] = { 0u, 0u };
        if (property_mode == 1) {
            learn_property_ids[0] = (uint32_t)PROP_OBJECT_NAME;
        } else if (property_mode == 2) {
            learn_property_ids[0] = (uint32_t)PROP_ALL;
        } else if (property_mode == 3) {
            learn_property_ids[0] = (uint32_t)json_integer_value(
                json_object_get(object, "property_id"));
        } else {
            learn_discovery_property_ids(object_type, learn_property_ids);
        }
        unsigned emitted = 0u;
        for (unsigned j = 0; j < property_counts[i]; ++j) {
            uint32_t property_id = learn_property_ids[j];
            BACNET_PROPERTY_REFERENCE *property =
                &properties[property_offset + emitted];
            property->propertyIdentifier = property_id;
            uint32_t requested_array_index = property_mode == 3
                ? (uint32_t)json_integer_value(json_object_get(object, "array_index"))
                : BACNET_ARRAY_ALL;
            property->propertyArrayIndex = requested_array_index;
            property->value = NULL;
            property->next = emitted + 1u < property_counts[i]
                ? &properties[property_offset + emitted + 1u] : NULL;

            if (!rpm_all_mode) {
                rpm_expected[expected_offset].object_type = object_type;
                rpm_expected[expected_offset].object_instance = object_instance;
                rpm_expected[expected_offset].property_id = property_id;
                rpm_expected[expected_offset].array_index = requested_array_index;
                expected_offset++;
            }
            emitted++;
        }
        property_offset += property_counts[i];
    }

    uint8_t pdu[MAX_PDU] = { 0 };
    rpm_invoke_id = Send_Read_Property_Multiple_Request_Address(
        &rpm_target, (uint16_t)entry->max_apdu, pdu, sizeof(pdu), access);
    free(properties);
    free(access);
    free(property_counts);
    if (!rpm_invoke_id) {
        rpm_expected_count = 0u;
        rpm_all_mode = 0;
        rpm_all_saw_all = 0;
        if (rpm_all_results) {
            json_decref(rpm_all_results);
            rpm_all_results = NULL;
        }
        return NULL;
    }

    uint64_t start_ms = 0u, previous_ms = 0u, now_ms = 0u;
    uint64_t maintenance_ms = 0u;
    if (!monotonic_milliseconds(&start_ms)) {
        rpm_state = -6;
    } else {
        previous_ms = start_ms;
        while (rpm_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                rpm_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= (uint64_t)timeout_ms) break;
            uint64_t remaining = (uint64_t)timeout_ms - elapsed;
            uint16_t receive_timeout =
                (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = { 0 };
            uint8_t rx[MAX_MPDU] = { 0 };
            uint16_t received =
                datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0) npdu_handler(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                rpm_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds(
                (uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                datalink_maintenance_timer(1u);
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(rpm_invoke_id) && rpm_state == 0)
                rpm_state = -5;
        }
    }

    json_t *result = NULL;
    if (rpm_all_mode) {
        if (rpm_state == 1 && rpm_result_count > 0u && !rpm_all_saw_all) {
            result = rpm_all_results;
            rpm_all_results = NULL;
        }
    } else if (rpm_state == 1 && rpm_result_count == rpm_expected_count) {
        result = json_array();
        if (result) {
            for (unsigned i = 0; i < rpm_expected_count; ++i) {
                if (!rpm_expected[i].seen || !rpm_expected[i].record ||
                    json_array_append(result, rpm_expected[i].record) != 0) {
                    json_decref(result);
                    result = NULL;
                    break;
                }
            }
        }
    }
    rpm_last_state = rpm_state;
    rpm_last_error_class = rpm_error_class;
    rpm_last_error_code = rpm_error_code;
    rpm_last_abort_reason = rpm_abort_reason;
    rpm_last_reject_reason = rpm_reject_reason;
    if (rpm_invoke_id && !tsm_invoke_id_free(rpm_invoke_id))
        tsm_free_invoke_id(rpm_invoke_id);
    rpm_invoke_id = 0u;
    rpm_state = 0;
    for (unsigned i = 0; i < rpm_expected_count; ++i) {
        if (rpm_expected[i].record) json_decref(rpm_expected[i].record);
        memset(&rpm_expected[i], 0, sizeof(rpm_expected[i]));
    }
    rpm_expected_count = 0u;
    rpm_result_count = 0u;
    rpm_next_expected_index = 0u;
    rpm_all_mode = 0;
    rpm_all_saw_all = 0;
    if (rpm_all_results) { json_decref(rpm_all_results); rpm_all_results = NULL; }
    return result;
}

static json_t *read_object_all_properties_rpm(
    const discovery_entry_t *entry, uint32_t object_type,
    uint32_t object_instance, unsigned timeout_ms)
{
    json_t *objects = json_array();
    json_t *object = json_pack("{s:i,s:I}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance);
    if (!objects || !object || json_array_append(objects, object) != 0) {
        if (objects) json_decref(objects);
        if (object) json_decref(object);
        return NULL;
    }
    json_decref(object);
    json_t *result = read_object_values_rpm_group(
        entry, objects, 0u, 1u, timeout_ms, 2);
    json_decref(objects);
    return result;
}

static json_t *read_object_name_rpm_group(
    const discovery_entry_t *entry, const json_t *objects,
    unsigned first, unsigned count, unsigned timeout_ms)
{
    return read_object_values_rpm_group(
        entry, objects, first, count, timeout_ms, 1);
}

static json_t *read_object_properties_rpm_group(
    const discovery_entry_t *entry, const json_t *objects,
    unsigned first, unsigned count, unsigned timeout_ms)
{
    return read_object_values_rpm_group(
        entry, objects, first, count, timeout_ms, 0);
}

static int append_object_name_read_property(
    json_t *names, const discovery_entry_t *entry, const json_t *object,
    unsigned timeout_ms)
{
    json_t *type = json_object_get((json_t *)object, "object_type");
    json_t *instance = json_object_get((json_t *)object, "object_instance");
    if (!json_is_integer(type) || !json_is_integer(instance)) return 0;
    json_t *value = read_object_property(entry,
        (uint32_t)json_integer_value(type),
        (uint32_t)json_integer_value(instance),
        PROP_OBJECT_NAME, BACNET_ARRAY_ALL, timeout_ms);
    json_t *record = json_pack("{s:O,s:i,s:I,s:s}",
        "object", (json_t *)object,
        "property_id", (int)PROP_OBJECT_NAME,
        "array_index", (json_int_t)BACNET_ARRAY_ALL,
        "status", value ? "success" : "read_error");
    if (record && value) {
        if (json_object_set_new(record, "typed_value", value) != 0) {
            json_decref(record);
            return 0;
        }
    } else if (value) {
        json_decref(value);
    }
    if (!record || json_array_append_new(names, record) != 0) {
        if (record) json_decref(record);
        return 0;
    }
    return 1;
}

static json_t *read_object_names(
    const discovery_entry_t *entry, const json_t *objects,
    int rpm_supported, int segmentation_transmit_supported,
    unsigned local_max_apdu, unsigned timeout_ms, const char **strategy)
{
    if (strategy) *strategy = "unavailable";
    size_t object_count = json_array_size(objects);
    if (!entry || !json_is_array(objects) || object_count == 0u ||
        object_count > BACNET_RPM_MAX_SPECS) return NULL;
    json_t *names = json_array();
    if (!names) return NULL;

    if (!rpm_supported) {
        if (strategy) *strategy = "individual_read_property";
        for (size_t i = 0; i < object_count; ++i) {
            if (!append_object_name_read_property(
                    names, entry, json_array_get((json_t *)objects, i), timeout_ms)) {
                json_decref(names);
                return NULL;
            }
        }
        return names;
    }

    /* The Niagara first-shot is segmented. The pinned upstream client helper
     * only offers unsegmented transmission; attempt one request if it fits. */
    if (segmentation_transmit_supported) {
        json_t *single = read_object_name_rpm_group(
            entry, objects, 0u, (unsigned)object_count, timeout_ms);
        if (single) {
            if (strategy) *strategy = "rpm_single_unsegmented";
            json_decref(names);
            return single;
        }
    }

    if (strategy) *strategy = "rpm_apdu_groups";
    unsigned negotiated = local_max_apdu < entry->max_apdu
        ? local_max_apdu : entry->max_apdu;
    unsigned group_size = negotiated / 50u;
    if (group_size == 0u) group_size = 1u;
    unsigned offset = 0u;
    while (offset < object_count) {
        unsigned current = group_size;
        if (current > object_count - offset)
            current = (unsigned)object_count - offset;
        json_t *group = NULL;
        for (;;) {
            group = read_object_name_rpm_group(
                entry, objects, offset, current, timeout_ms);
            if (group) break;
            if (current > 4u) {
                current /= 2u;
                if (current == 0u) current = 1u;
                continue;
            }
            if (strategy) *strategy = "rpm_groups_with_individual_fallback";
            for (unsigned i = 0; i < current; ++i) {
                if (!append_object_name_read_property(names, entry,
                        json_array_get((json_t *)objects, offset + i), timeout_ms)) {
                    json_decref(names);
                    return NULL;
                }
            }
            break;
        }
        if (group) {
            for (size_t i = 0; i < json_array_size(group); ++i) {
                if (json_array_append(names, json_array_get(group, i)) != 0) {
                    json_decref(group);
                    json_decref(names);
                    return NULL;
                }
            }
            json_decref(group);
        }
        unsigned completed_first = offset;
        offset += current;
        group_size = adaptive_rpm_group_size(
            negotiated, objects, completed_first, current, 1);
    }
    return names;
}



static int append_object_learn_properties_read_property(
    json_t *values, const discovery_entry_t *entry,
    const json_t *object, unsigned timeout_ms)
{
    json_t *type = json_object_get((json_t *)object, "object_type");
    json_t *instance = json_object_get((json_t *)object, "object_instance");
    if (!json_is_integer(type) || !json_is_integer(instance)) return 0;
    uint32_t object_type = (uint32_t)json_integer_value(type);
    uint32_t object_instance = (uint32_t)json_integer_value(instance);
    uint32_t property_ids[2];
    learn_discovery_property_ids(object_type, property_ids);

    for (size_t i = 0; i < 2u; ++i) {
        uint32_t property_id = property_ids[i];
        json_t *value = read_object_property(entry, object_type,
            object_instance, property_id, BACNET_ARRAY_ALL, timeout_ms);
        json_t *record = json_pack("{s:O,s:i,s:I,s:s}",
            "object", (json_t *)object,
            "property_id", (int)property_id,
            "array_index", (json_int_t)BACNET_ARRAY_ALL,
            "status", value ? "success" : "read_error");
        if (record && value) {
            if (json_object_set_new(record, "typed_value", value) != 0) {
                json_decref(record);
                return 0;
            }
        } else if (value) {
            json_decref(value);
        }
        if (!record || json_array_append_new(values, record) != 0) {
            if (record) json_decref(record);
            return 0;
        }
    }
    return 1;
}

static json_t *read_learn_discovery_properties(
    const discovery_entry_t *entry, const json_t *objects,
    int rpm_supported, int segmentation_transmit_supported,
    unsigned local_max_apdu, unsigned timeout_ms, const char **strategy)
{
    if (strategy) *strategy = "unavailable";
    size_t object_count = json_array_size(objects);
    if (!entry || !json_is_array(objects) || object_count == 0u ||
        object_count > BACNET_RPM_MAX_SPECS) return NULL;

    json_t *values = json_array();
    if (!values) return NULL;
    if (!rpm_supported) {
        if (strategy) *strategy = "individual_read_property";
        for (size_t i = 0; i < object_count; ++i) {
            if (!append_object_learn_properties_read_property(
                    values, entry, json_array_get((json_t *)objects, i), timeout_ms)) {
                json_decref(values);
                return NULL;
            }
        }
        return values;
    }

    if (segmentation_transmit_supported) {
        json_t *single = read_object_properties_rpm_group(
            entry, objects, 0u, (unsigned)object_count, timeout_ms);
        if (single) {
            if (strategy) *strategy = "rpm_single_unsegmented";
            json_decref(values);
            return single;
        }
    }

    if (strategy) *strategy = "rpm_apdu_groups";
    unsigned negotiated = local_max_apdu < entry->max_apdu
        ? local_max_apdu : entry->max_apdu;
    unsigned group_size = negotiated / 50u;
    if (group_size == 0u) group_size = 1u;
    unsigned offset = 0u;
    while (offset < object_count) {
        unsigned current = group_size;
        if (current > object_count - offset)
            current = (unsigned)object_count - offset;
        json_t *group = NULL;
        for (;;) {
            group = read_object_properties_rpm_group(
                entry, objects, offset, current, timeout_ms);
            if (group) break;
            if (current > 4u) {
                current /= 2u;
                if (current == 0u) current = 1u;
                continue;
            }
            if (strategy) *strategy = "rpm_groups_with_individual_fallback";
            for (unsigned i = 0; i < current; ++i) {
                if (!append_object_learn_properties_read_property(
                        values, entry, json_array_get((json_t *)objects, offset + i),
                        timeout_ms)) {
                    json_decref(values);
                    return NULL;
                }
            }
            break;
        }
        unsigned completed_first = offset;
        if (group) {
            for (size_t i = 0; i < json_array_size(group); ++i) {
                if (json_array_append(values, json_array_get(group, i)) != 0) {
                    json_decref(group);
                    json_decref(values);
                    return NULL;
                }
            }
            json_decref(group);
        }
        offset += current;
        group_size = adaptive_rpm_group_size(
            negotiated, objects, completed_first, current, 0);
    }
    return values;
}

static int add_discovery_evidence(
    json_t *evidence,
    const char *id,
    const char *field,
    const char *source,
    const json_t *typed_value)
{
    if (!evidence || !id || !field || !source || !json_is_object(typed_value)) {
        return 0;
    }
    json_t *value = json_object_get((json_t *)typed_value, "value");
    char *serialized = NULL;
    const char *text_value = NULL;
    if (json_is_string(value)) {
        text_value = json_string_value(value);
    } else {
        serialized = json_dumps(value, JSON_COMPACT | JSON_ENSURE_ASCII);
        text_value = serialized;
    }
    if (!value || json_is_null(value) || !text_value || !*text_value) {
        free(serialized);
        return 1; /* A successful read with an empty value is not identity evidence. */
    }
    char evidence_id[96];
    int written = snprintf(evidence_id, sizeof(evidence_id), "bacnet.%s.%s", id, source);
    if (written < 0 || (size_t)written >= sizeof(evidence_id)) {
        free(serialized);
        return 0;
    }
    json_t *item = json_pack("{s:s,s:s,s:s,s:s}",
        "id", evidence_id, "field", field, "value", text_value, "source", source);
    free(serialized);
    if (!item) return 0;
    int ok = json_array_append_new(evidence, item) == 0;
    return ok;
}

static json_t *discover_device_properties(
    const discovery_entry_t *entry,
    unsigned timeout_ms)
{
    static const struct {
        const char *key;
        uint32_t property_id;
        BACNET_ARRAY_INDEX array_index;
    } requested[] = {
        { "object_name", 77u, BACNET_ARRAY_ALL },
        { "object_list_count", 76u, 0u },
        { "protocol_services_supported", 97u, BACNET_ARRAY_ALL },
        { "vendor_name", 121u, BACNET_ARRAY_ALL },
        { "model_name", 70u, BACNET_ARRAY_ALL },
        { "firmware_revision", 44u, BACNET_ARRAY_ALL },
        { "application_software_version", 12u, BACNET_ARRAY_ALL }
    };
    json_t *properties = json_object();
    if (!properties) return NULL;
    for (size_t i = 0; i < sizeof(requested) / sizeof(requested[0]); ++i) {
        json_t *value = read_discovery_property(
            entry, requested[i].property_id, requested[i].array_index, timeout_ms);
        if (value) {
            if (json_object_set_new(properties, requested[i].key, value) != 0) {
                json_decref(properties);
                return NULL;
            }
        }
    }
    return properties;
}

static json_t *make_bacnet_discovery_observation(
    const worker_t *w,
    const discovery_entry_t *entry,
    const char *protocol_address,
    uint64_t observed_at_unix_ms,
    const json_t *properties)
{
    char observation_id[37];
    char vendor_value[16];
    if (!make_uuid(observation_id)) return NULL;
    int vendor_length = snprintf(vendor_value, sizeof(vendor_value), "%u",
        (unsigned)entry->vendor_id);
    if (vendor_length < 0 || (size_t)vendor_length >= sizeof(vendor_value)) return NULL;

    json_t *observation = json_object();
    json_t *evidence = json_array();
    json_t *vendor_evidence = json_object();
    if (!observation || !evidence || !vendor_evidence) {
        if (observation) json_decref(observation);
        if (evidence) json_decref(evidence);
        if (vendor_evidence) json_decref(vendor_evidence);
        return NULL;
    }

    int ok =
        json_object_set_new(vendor_evidence, "id", json_string("bacnet.vendor_id")) == 0
        && json_object_set_new(vendor_evidence, "field",
            json_string("vendor_identifier")) == 0
        && json_object_set_new(vendor_evidence, "value", json_string(vendor_value)) == 0
        && json_object_set_new(vendor_evidence, "source",
            json_string("bacnet.i_am")) == 0;
    if (ok) ok = json_array_append(evidence, vendor_evidence) == 0;
    json_decref(vendor_evidence);

    static const struct {
        const char *key;
        const char *id;
        const char *field;
    } evidence_fields[] = {
        { "object_name", "object_name", "object_name" },
        { "object_list_count", "object_list_count", "object_list_count" },
        { "protocol_services_supported", "protocol_services_supported", "protocol_services_supported" },
        { "vendor_name", "vendor_name", "manufacturer" },
        { "model_name", "model_name", "model" },
        { "firmware_revision", "firmware_revision", "firmware" },
        { "application_software_version", "application_software_version", "application_software_version" }
    };
    for (size_t i = 0; ok && properties &&
         i < sizeof(evidence_fields) / sizeof(evidence_fields[0]); ++i) {
        json_t *typed_value = json_object_get((json_t *)properties, evidence_fields[i].key);
        if (typed_value) {
            ok = add_discovery_evidence(evidence, evidence_fields[i].id,
                evidence_fields[i].field, "bacnet.read_property", typed_value);
        }
    }
    json_t *object_name = properties
        ? json_object_get((json_t *)properties, "object_name") : NULL;
    json_t *character_set = object_name
        ? json_object_get(object_name, "character_set") : NULL;
    if (ok && json_is_integer(character_set)) {
        char charset_value[16];
        int n = snprintf(charset_value, sizeof(charset_value), "%lld",
            (long long)json_integer_value(character_set));
        if (n < 0 || (size_t)n >= sizeof(charset_value)) {
            ok = 0;
        } else {
            json_t *charset_typed = json_pack("{s:s,s:s}",
                "value_type", "unsigned", "value", charset_value);
            if (!charset_typed) ok = 0;
            else {
                ok = add_discovery_evidence(evidence, "object_name_character_set",
                    "character_set", "bacnet.read_property", charset_typed);
                json_decref(charset_typed);
            }
        }
    }

    if (ok) {
        ok =
            json_object_set_new(observation, "id", json_string(observation_id)) == 0
            && json_object_set_new(observation, "source_driver_id",
                json_string(w->driver_instance_id)) == 0
            && json_object_set_new(observation, "protocol", json_string("bacnet")) == 0
            && json_object_set_new(observation, "protocol_address",
                json_string(protocol_address)) == 0
            && json_object_set_new(observation, "observed_at_unix_ms",
                json_integer((json_int_t)observed_at_unix_ms)) == 0
            && json_object_set_new(observation, "confidence_basis_points",
                json_integer(entry->address_conflict ? 2500 : 9000)) == 0
            && json_object_set(observation, "identity_evidence", evidence) == 0;
    }
    json_decref(evidence);
    if (!ok) {
        json_decref(observation);
        return NULL;
    }
    return observation;
}

static json_t *do_discover(worker_t *w, json_t *p, const char **kind) {
    json_int_t low, high, timeout, maximum;
    if (!valid_bacnet_discover_keys(p) ||
        !intval(p, "low_device_instance", &low) ||
        !intval(p, "high_device_instance", &high) ||
        !intval(p, "timeout_ms", &timeout) ||
        !intval(p, "max_devices", &maximum) ||
        low < 0 || high < low || high > BACNET_MAX_INSTANCE ||
        timeout < 100 || timeout > 10000 ||
        maximum < 1 || maximum > (json_int_t)BACNET_DISCOVERY_MAX) {
        *kind = "discover_error";
        return error_payload("INVALID_DISCOVERY",
            "Expected bounded device-instance range, timeout_ms 100..10000 and max_devices 1..128");
    }

    memset(discovery_entries, 0, sizeof(discovery_entries));
    discovery_count = 0;
    discovery_limit = (unsigned)maximum;
    discovery_low = (uint32_t)low;
    discovery_high = (uint32_t)high;
    discovery_overflow = 0;
    Send_WhoIs((int32_t)low, (int32_t)high);

    uint64_t start_ms = 0, previous_ms = 0, now_ms = 0;
    uint64_t maintenance_ms = 0;
    unsigned elapsed_ms = 0;
    if (!monotonic_milliseconds(&start_ms)) {
        *kind = "discover_error";
        return error_payload("MONOTONIC_CLOCK_FAILED", "Unable to read monotonic clock");
    }
    previous_ms = start_ms;
    while (!discovery_overflow) {
        if (!monotonic_milliseconds(&now_ms) || now_ms < start_ms || now_ms < previous_ms) {
            *kind = "discover_error";
            return error_payload("MONOTONIC_CLOCK_FAILED", "Monotonic clock became unavailable or moved backwards");
        }
        uint64_t elapsed = now_ms - start_ms;
        if (elapsed >= (uint64_t)timeout) break;
        uint64_t remaining = (uint64_t)timeout - elapsed;
        uint16_t receive_timeout = (uint16_t)(remaining < 100u ? remaining : 100u);
        BACNET_ADDRESS source = {0};
        uint8_t rx[MAX_MPDU] = {0};
        uint16_t n = datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
        if (n > 0) npdu_handler(&source, rx, n);
        if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
            *kind = "discover_error";
            return error_payload("MONOTONIC_CLOCK_FAILED", "Monotonic clock became unavailable or moved backwards");
        }
        uint64_t delta_ms = now_ms - previous_ms;
        tsm_timer_milliseconds((uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
        maintenance_ms += delta_ms;
        while (maintenance_ms >= 1000u) {
            datalink_maintenance_timer(1u);
            maintenance_ms -= 1000u;
        }
        previous_ms = now_ms;
    }
    if (!monotonic_milliseconds(&now_ms) || now_ms < start_ms) {
        *kind = "discover_error";
        return error_payload("MONOTONIC_CLOCK_FAILED", "Monotonic clock became unavailable or moved backwards");
    }
    uint64_t total_elapsed = now_ms - start_ms;
    elapsed_ms = (unsigned)(total_elapsed > (uint64_t)UINT_MAX ? UINT_MAX : total_elapsed);

    json_t *devices = json_array();
    json_t *observations = json_array();
    unsigned unsupported_source_count = 0;
    if (!devices || !observations) {
        if (devices) json_decref(devices);
        if (observations) json_decref(observations);
        *kind = "discover_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate discovery result");
    }
    for (unsigned i = 0; i < discovery_count; ++i) {
        const discovery_entry_t *entry = &discovery_entries[i];
        char mac_hex[MAX_MAC_LEN * 2u + 1u] = {0};
        char adr_hex[MAX_MAC_LEN * 2u + 1u] = {0};
        for (unsigned j = 0; j < entry->source.mac_len && j < MAX_MAC_LEN; ++j)
            snprintf(mac_hex + j * 2u, sizeof(mac_hex) - j * 2u, "%02X", entry->source.mac[j]);
        for (unsigned j = 0; j < entry->source.len && j < MAX_MAC_LEN; ++j)
            snprintf(adr_hex + j * 2u, sizeof(adr_hex) - j * 2u, "%02X", entry->source.adr[j]);
        json_t *properties = entry->source.mac_len == 6u
            ? discover_device_properties(entry, (unsigned)timeout) : NULL;
        json_t *device = json_pack("{s:i,s:i,s:i,s:i,s:i,s:s,s:i,s:s,s:b}",
            "device_instance", (int)entry->device_instance,
            "max_apdu", (int)entry->max_apdu,
            "segmentation", entry->segmentation,
            "vendor_id", (int)entry->vendor_id,
            "source_network", (int)entry->source.net,
            "source_mac_hex", mac_hex,
            "source_mac_length", (int)entry->source.mac_len,
            "source_address_hex", adr_hex,
            "address_conflict", entry->address_conflict != 0);
        if (device && properties &&
            json_object_set(device, "properties", properties) != 0) {
            json_decref(device);
            json_decref(properties);
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("OUT_OF_MEMORY",
                "Unable to attach Niagara-compatible Device properties");
        }
        if (properties) json_decref(properties);
        if (!device || json_array_append_new(devices, device) != 0) {
            if (device) json_decref(device);
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("OUT_OF_MEMORY", "Unable to build bounded discovery result");
        }

        /* BACnet/IP source MAC is IPv4 octets followed by the UDP port. */
        if (entry->source.mac_len != 6u) {
            unsupported_source_count++;
            continue;
        }
        char protocol_address[96];
        int address_length = snprintf(protocol_address, sizeof(protocol_address),
            "%u.%u.%u.%u:%u/device-instance/%u",
            (unsigned)entry->source.mac[0], (unsigned)entry->source.mac[1],
            (unsigned)entry->source.mac[2], (unsigned)entry->source.mac[3],
            ((unsigned)entry->source.mac[4] << 8) | (unsigned)entry->source.mac[5],
            (unsigned)entry->device_instance);
        time_t observed_seconds = time(NULL);
        if (address_length < 0 || (size_t)address_length >= sizeof(protocol_address)
            || observed_seconds < 0
            || (uint64_t)observed_seconds > (uint64_t)INT64_MAX / 1000u) {
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("DISCOVERY_IDENTITY_FAILED",
                "BACnet/IP discovery source address or wall-clock timestamp is invalid");
        }
        json_t *observation = make_bacnet_discovery_observation(
            w, entry, protocol_address, (uint64_t)observed_seconds * 1000u,
            json_array_get(devices, json_array_size(devices) - 1) ?
                json_object_get(json_array_get(devices, json_array_size(devices) - 1), "properties") : NULL);
        if (!observation || json_array_append(observations, observation) != 0) {
            if (observation) json_decref(observation);
            json_decref(devices);
            json_decref(observations);
            *kind = "discover_error";
            return error_payload("OUT_OF_MEMORY", "Unable to build BACnet discovery observation");
        }
        json_decref(observation);
    }
    *kind = "discover_result";
    return json_pack("{s:o,s:o,s:i,s:i,s:i,s:b,s:b}",
        "devices", devices, "observations", observations,
        "elapsed_ms", (int)elapsed_ms,
        "response_count", (int)discovery_count,
        "unsupported_source_count", (int)unsupported_source_count,
        "complete", !discovery_overflow, "overflow", discovery_overflow != 0);
}

static json_t *do_read(worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, type_value, instance_value, property_value, timeout_value;
    json_int_t array_index_value = (json_int_t)BACNET_ARRAY_ALL;
    BACNET_ARRAY_INDEX array_index = BACNET_ARRAY_ALL;
    const discovery_entry_t *entry = NULL;
    json_t *array_index_json = json_object_get(payload, "array_index");
    if (array_index_json) {
        if (!json_is_integer(array_index_json)) {
            *kind = "read_error";
            return error_payload("INVALID_READ",
                "array_index must be an integer in the BACnet unsigned 32-bit range");
        }
        array_index_value = json_integer_value(array_index_json);
        if (array_index_value < 0 || (uint64_t)array_index_value > UINT32_MAX) {
            *kind = "read_error";
            return error_payload("INVALID_READ",
                "array_index is outside the BACnet unsigned 32-bit range");
        }
        array_index = (BACNET_ARRAY_INDEX)(uint32_t)array_index_value;
    }
    if (!valid_bacnet_read_keys(payload)
        || !intval(payload, "device_instance", &device_value)
        || device_value < 0 || device_value > BACNET_MAX_INSTANCE
        || !intval(payload, "object_type", &type_value)
        || type_value < 0 || type_value >= MAX_BACNET_OBJECT_TYPE
        || !intval(payload, "object_instance", &instance_value)
        || instance_value < 0 || instance_value > BACNET_MAX_INSTANCE
        || !intval(payload, "property_id", &property_value)
        || property_value < 0 || property_value >= MAX_BACNET_PROPERTY_ID
        || !intval(payload, "timeout_ms", &timeout_value)
        || timeout_value < 100 || timeout_value > 30000
        || (unsigned)timeout_value != w->timeout_ms) {
        *kind = "read_error";
        return error_payload("INVALID_READ",
            "BACnet ReadProperty parameters are invalid or outside worker scope");
    }

    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "read_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "ReadProperty requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "read_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "ReadProperty requires a previously discovered, unambiguous BACnet device");
    }

    uint8_t raw[MAX_VALUE_BYTES];
    size_t raw_length = 0u;
    if (!read_object_property_raw(
            entry, (uint32_t)type_value, (uint32_t)instance_value,
            (uint32_t)property_value, array_index, (unsigned)timeout_value,
            raw, sizeof(raw), &raw_length)) {
        *kind = "read_error";
        return error_payload("READ_PROPERTY_FAILED",
            "BACnet ReadProperty failed, timed out, or returned no application data");
    }
    json_t *decoded = avic_bacnet_decode_application_value_or_sequence(raw, raw_length);
    if (!decoded) {
        *kind = "read_error";
        return error_payload("UNSUPPORTED_OR_MALFORMED_APPLICATION_DATA",
            "ReadProperty ACK did not contain supported BACnet application data");
    }

    int delivery = avic_bacnet_telemetry_publish_read(
        w->telemetry, (uint32_t)device_value, (uint32_t)type_value,
        (uint32_t)instance_value, (uint32_t)property_value,
        (uint32_t)array_index, decoded, 0u);
    if (delivery < 0) {
        json_decref(decoded);
        *kind = "read_error";
        return error_payload("TELEMETRY_INGRESS_REJECTED",
            "BACnet value decoded but trusted Station Runtime rejected the telemetry batch");
    }

    json_t *result = json_pack("{s:i,s:i,s:i,s:i,s:I,s:i,s:o,s:s}",
        "device_instance", (int)device_value,
        "object_type", (int)type_value,
        "object_instance", (int)instance_value,
        "property_id", (int)property_value,
        "array_index", (json_int_t)array_index,
        "application_data_length", (int)raw_length,
        "typed_value", decoded,
        "telemetry_delivery",
        delivery == 1 ? "ingress_admitted" : (delivery == 2 ? "disabled" : "unmapped"));
    if (!result) {
        json_decref(decoded);
        *kind = "read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build ReadProperty result");
    }
    *kind = "read_result";
    return result;
}


static const discovery_entry_t *find_unique_discovery_entry(uint32_t device_instance)
{
    const discovery_entry_t *match = NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance != device_instance) continue;
        if (match || discovery_entries[i].address_conflict) return NULL;
        match = &discovery_entries[i];
    }
    return match;
}

static const char *schedule_kind_from_name(const char *name,
    avic_bacnet_schedule_kind_t *kind)
{
    if (!name || !kind) return NULL;
    if (strcmp(name, "boolean") == 0) {
        *kind = AVIC_BACNET_SCHEDULE_KIND_BOOLEAN;
        return "boolean";
    }
    if (strcmp(name, "numeric") == 0) {
        *kind = AVIC_BACNET_SCHEDULE_KIND_NUMERIC;
        return "numeric";
    }
    if (strcmp(name, "enum") == 0) {
        *kind = AVIC_BACNET_SCHEDULE_KIND_ENUM;
        return "enum";
    }
    if (strcmp(name, "string") == 0) {
        *kind = AVIC_BACNET_SCHEDULE_KIND_STRING;
        return "string";
    }
    return NULL;
}

static const char *schedule_kind_name(avic_bacnet_schedule_kind_t kind)
{
    switch (kind) {
        case AVIC_BACNET_SCHEDULE_KIND_BOOLEAN: return "boolean";
        case AVIC_BACNET_SCHEDULE_KIND_NUMERIC: return "numeric";
        case AVIC_BACNET_SCHEDULE_KIND_ENUM: return "enum";
        case AVIC_BACNET_SCHEDULE_KIND_STRING: return "string";
    }
    return NULL;
}

static int schedule_kind_from_present_value(
    const uint8_t *raw, size_t raw_length,
    avic_bacnet_schedule_kind_t *kind)
{
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    if (!raw || raw_length == 0u || raw_length > UINT32_MAX || !kind) return 0;
    int consumed = bacapp_decode_application_data(
        raw, (uint32_t)raw_length, &decoded);
    if (consumed <= 0 || (size_t)consumed != raw_length ||
        decoded.context_specific) return 0;
    switch (decoded.tag) {
        case BACNET_APPLICATION_TAG_BOOLEAN:
            *kind = AVIC_BACNET_SCHEDULE_KIND_BOOLEAN;
            return 1;
        case BACNET_APPLICATION_TAG_REAL:
            *kind = AVIC_BACNET_SCHEDULE_KIND_NUMERIC;
            return 1;
        case BACNET_APPLICATION_TAG_ENUMERATED:
            *kind = AVIC_BACNET_SCHEDULE_KIND_ENUM;
            return 1;
        case BACNET_APPLICATION_TAG_CHARACTER_STRING:
            *kind = AVIC_BACNET_SCHEDULE_KIND_STRING;
            return 1;
        default:
            return 0;
    }
}

static int schedule_value_matches_kind(
    avic_bacnet_schedule_kind_t kind,
    const BACNET_APPLICATION_DATA_VALUE *value)
{
    if (!value) return 0;
    if (value->tag == BACNET_APPLICATION_TAG_NULL) return 1;
    switch (kind) {
        case AVIC_BACNET_SCHEDULE_KIND_BOOLEAN:
            return value->tag == BACNET_APPLICATION_TAG_BOOLEAN ||
                (value->tag == BACNET_APPLICATION_TAG_ENUMERATED &&
                    value->type.Enumerated <= 1u);
        case AVIC_BACNET_SCHEDULE_KIND_NUMERIC:
            return value->tag == BACNET_APPLICATION_TAG_REAL;
        case AVIC_BACNET_SCHEDULE_KIND_ENUM:
            if (value->tag == BACNET_APPLICATION_TAG_UNSIGNED_INT)
                return value->type.Unsigned_Int <= (BACNET_UNSIGNED_INTEGER)INT32_MAX;
            if (value->tag == BACNET_APPLICATION_TAG_SIGNED_INT) return 1;
            return value->tag == BACNET_APPLICATION_TAG_ENUMERATED &&
                value->type.Enumerated <= (uint32_t)INT32_MAX;
        case AVIC_BACNET_SCHEDULE_KIND_STRING:
            return value->tag == BACNET_APPLICATION_TAG_CHARACTER_STRING;
        default:
            return 0;
    }
}

static json_t *decode_schedule_typed_scalar(
    const uint8_t *raw, size_t raw_length,
    avic_bacnet_schedule_kind_t schedule_kind)
{
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    if (!raw || raw_length == 0u || raw_length > UINT32_MAX) return NULL;
    int consumed = bacapp_decode_application_data(
        raw, (uint32_t)raw_length, &decoded);
    if (consumed <= 0 || (size_t)consumed != raw_length ||
        decoded.context_specific ||
        !schedule_value_matches_kind(schedule_kind, &decoded)) {
        return NULL;
    }
    return avic_bacnet_decode_application_value(raw, raw_length);
}

static json_t *do_read_schedule(worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, object_type_value, object_instance_value;
    json_int_t protocol_revision_value, timeout_value;
    const char *schedule_kind_text = strval(payload, "schedule_kind");
    int infer_schedule_kind = schedule_kind_text &&
        strcmp(schedule_kind_text, "auto") == 0;
    avic_bacnet_schedule_kind_t schedule_kind = AVIC_BACNET_SCHEDULE_KIND_BOOLEAN;
    if (!valid_bacnet_schedule_read_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_type", &object_type_value) ||
        object_type_value != OBJECT_SCHEDULE ||
        !intval(payload, "object_instance", &object_instance_value) ||
        object_instance_value < 0 || object_instance_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "protocol_revision", &protocol_revision_value) ||
        protocol_revision_value < 1 || protocol_revision_value > 255 ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value > w->timeout_ms ||
        (!infer_schedule_kind &&
            !schedule_kind_from_name(schedule_kind_text, &schedule_kind))) {
        *kind = "read_schedule_error";
        return error_payload("INVALID_SCHEDULE_READ",
            "Expected Schedule object identity, auto or explicit Niagara schedule_kind, protocol_revision and configured timeout_ms");
    }

    const discovery_entry_t *entry =
        find_unique_discovery_entry((uint32_t)device_value);
    if (!entry) {
        *kind = "read_schedule_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Schedule import requires a previously discovered, unambiguous BACnet device");
    }

    uint8_t raw[MAX_SCHEDULE_PROPERTY_BYTES];
    size_t raw_length = 0u;
    if (!read_object_property_raw(entry, OBJECT_SCHEDULE,
            (uint32_t)object_instance_value, PROP_PRESENT_VALUE, BACNET_ARRAY_ALL,
            (unsigned)timeout_value, raw, sizeof(raw), &raw_length)) {
        *kind = "read_schedule_error";
        return error_payload("SCHEDULE_PRESENT_VALUE_READ_FAILED",
            "Unable to read Schedule Present_Value for type validation");
    }
    if (infer_schedule_kind) {
        if (!schedule_kind_from_present_value(raw, raw_length, &schedule_kind)) {
            *kind = "read_schedule_error";
            return error_payload("SCHEDULE_TYPE_INFERENCE_FAILED",
                "Present_Value application tag is not a supported Niagara Schedule type");
        }
        schedule_kind_text = schedule_kind_name(schedule_kind);
        if (!schedule_kind_text) {
            *kind = "read_schedule_error";
            return error_payload("SCHEDULE_TYPE_INFERENCE_FAILED",
                "Unable to map BACnet Present_Value tag to a Niagara Schedule type");
        }
    }
    json_t *present_value = decode_schedule_typed_scalar(
        raw, raw_length, schedule_kind);
    if (!present_value) {
        *kind = "read_schedule_error";
        return error_payload("SCHEDULE_TYPE_MISMATCH",
            "Schedule Present_Value does not match the selected Niagara schedule type");
    }

    json_t *status_flags = NULL;
    json_t *schedule_default = NULL;
    json_t *warnings = json_array();
    if (!warnings) {
        json_decref(present_value);
        *kind = "read_schedule_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Schedule warnings");
    }

    if (protocol_revision_value >= 4) {
        raw_length = 0u;
        if (read_object_property_raw(entry, OBJECT_SCHEDULE,
                (uint32_t)object_instance_value, PROP_STATUS_FLAGS, BACNET_ARRAY_ALL,
                (unsigned)timeout_value, raw, sizeof(raw), &raw_length)) {
            status_flags = avic_bacnet_decode_application_value(raw, raw_length);
        }
        if (!status_flags) {
            json_array_append_new(warnings, json_pack("{s:i,s:s}",
                "property_id", PROP_STATUS_FLAGS, "status", "unavailable"));
        }

        raw_length = 0u;
        if (read_object_property_raw(entry, OBJECT_SCHEDULE,
                (uint32_t)object_instance_value, PROP_SCHEDULE_DEFAULT, BACNET_ARRAY_ALL,
                (unsigned)timeout_value, raw, sizeof(raw), &raw_length)) {
            schedule_default = decode_schedule_typed_scalar(
                raw, raw_length, schedule_kind);
        }
        if (!schedule_default) {
            json_array_append_new(warnings, json_pack("{s:i,s:s}",
                "property_id", PROP_SCHEDULE_DEFAULT, "status", "unavailable_or_type_mismatch"));
        }
    }

    json_t *weekly_days = json_array();
    size_t total_schedule_time_values = 0u;
    if (!weekly_days) {
        json_decref(present_value);
        if (status_flags) json_decref(status_flags);
        if (schedule_default) json_decref(schedule_default);
        json_decref(warnings);
        *kind = "read_schedule_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Weekly_Schedule result");
    }
    for (uint32_t day_index = 1u; day_index <= 7u; ++day_index) {
        raw_length = 0u;
        if (!read_object_property_raw(entry, OBJECT_SCHEDULE,
                (uint32_t)object_instance_value, PROP_WEEKLY_SCHEDULE,
                (BACNET_ARRAY_INDEX)day_index, (unsigned)timeout_value,
                raw, sizeof(raw), &raw_length)) {
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            *kind = "read_schedule_error";
            return error_payload("WEEKLY_SCHEDULE_READ_FAILED",
                "One or more indexed Weekly_Schedule days could not be read");
        }
        json_t *day = avic_bacnet_decode_daily_schedule(
            raw, raw_length, (uint8_t)day_index, schedule_kind);
        json_t *day_count_value = day
            ? json_object_get(day, "time_value_count") : NULL;
        if (!day_count_value || !json_is_integer(day_count_value) ||
            json_integer_value(day_count_value) < 0 ||
            (size_t)json_integer_value(day_count_value) >
                512u - total_schedule_time_values) {
            if (day) json_decref(day);
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            *kind = "read_schedule_error";
            return error_payload("SCHEDULE_TIME_VALUE_LIMIT",
                "Weekly_Schedule exceeds the bounded total TimeValue limit");
        }
        total_schedule_time_values += (size_t)json_integer_value(day_count_value);
        if (!day || json_array_append_new(weekly_days, day) != 0) {
            if (day) json_decref(day);
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            *kind = "read_schedule_error";
            return error_payload("WEEKLY_SCHEDULE_DECODE_FAILED",
                "An indexed Weekly_Schedule day is malformed or incompatible with its Niagara type");
        }
    }

    json_t *exception_events = json_array();
    if (!exception_events) {
        json_decref(present_value);
        if (status_flags) json_decref(status_flags);
        if (schedule_default) json_decref(schedule_default);
        json_decref(warnings);
        json_decref(weekly_days);
        *kind = "read_schedule_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Exception_Schedule result");
    }

    raw_length = 0u;
    uint32_t exception_count = 0u;
    if (read_object_property_raw(entry, OBJECT_SCHEDULE,
            (uint32_t)object_instance_value, PROP_EXCEPTION_SCHEDULE,
            0u, (unsigned)timeout_value, raw, sizeof(raw), &raw_length)) {
        BACNET_APPLICATION_DATA_VALUE count_value = { 0 };
        int count_length = bacapp_decode_application_data(
            raw, (uint32_t)raw_length, &count_value);
        if (count_length > 0 && (size_t)count_length == raw_length &&
            count_value.tag == BACNET_APPLICATION_TAG_UNSIGNED_INT &&
            count_value.type.Unsigned_Int <= 128u) {
            exception_count = (uint32_t)count_value.type.Unsigned_Int;
        } else {
            json_array_append_new(warnings, json_pack("{s:i,s:s}",
                "property_id", PROP_EXCEPTION_SCHEDULE, "status", "invalid_array_count"));
        }
    } else {
        json_array_append_new(warnings, json_pack("{s:i,s:s}",
            "property_id", PROP_EXCEPTION_SCHEDULE, "status", "unavailable"));
    }

    for (uint32_t event_index = 1u; event_index <= exception_count; ++event_index) {
        raw_length = 0u;
        if (!read_object_property_raw(entry, OBJECT_SCHEDULE,
                (uint32_t)object_instance_value, PROP_EXCEPTION_SCHEDULE,
                (BACNET_ARRAY_INDEX)event_index, (unsigned)timeout_value,
                raw, sizeof(raw), &raw_length)) {
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            json_decref(exception_events);
            *kind = "read_schedule_error";
            return error_payload("EXCEPTION_SCHEDULE_READ_FAILED",
                "One or more indexed Exception_Schedule entries could not be read");
        }
        json_t *decoded_event = avic_bacnet_decode_exception_schedule(
            raw, raw_length, schedule_kind);
        json_t *decoded_events = decoded_event
            ? json_object_get(decoded_event, "events") : NULL;
        if (!json_is_array(decoded_events) || json_array_size(decoded_events) != 1u) {
            if (decoded_event) json_decref(decoded_event);
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            json_decref(exception_events);
            *kind = "read_schedule_error";
            return error_payload("EXCEPTION_SCHEDULE_DECODE_FAILED",
                "An indexed SpecialEvent is malformed or incompatible with its Niagara type");
        }
        json_t *event = json_array_get(decoded_events, 0u);
        json_t *event_count_value = json_object_get(decoded_event, "time_value_count");
        if (!event_count_value || !json_is_integer(event_count_value) ||
            json_integer_value(event_count_value) < 0 ||
            (size_t)json_integer_value(event_count_value) >
                512u - total_schedule_time_values) {
            json_decref(decoded_event);
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            json_decref(exception_events);
            *kind = "read_schedule_error";
            return error_payload("SCHEDULE_TIME_VALUE_LIMIT",
                "Weekly_Schedule and Exception_Schedule exceed the bounded total TimeValue limit");
        }
        total_schedule_time_values += (size_t)json_integer_value(event_count_value);
        json_object_set_new(event, "source_index", json_integer((json_int_t)(event_index - 1u)));
        if (json_array_append(exception_events, event) != 0) {
            json_decref(decoded_event);
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            json_decref(exception_events);
            *kind = "read_schedule_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append Exception_Schedule event");
        }
        json_decref(decoded_event);
    }

    json_t *calendars = json_array();
    if (!calendars) {
        json_decref(present_value);
        if (status_flags) json_decref(status_flags);
        if (schedule_default) json_decref(schedule_default);
        json_decref(warnings);
        json_decref(weekly_days);
        json_decref(exception_events);
        *kind = "read_schedule_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate Calendar import result");
    }
    size_t total_calendar_entries = 0u;
    for (size_t event_index = 0u; event_index < json_array_size(exception_events); ++event_index) {
        json_t *event = json_array_get(exception_events, event_index);
        const char *period_kind = json_string_value(json_object_get(event, "period_kind"));
        if (!period_kind || strcmp(period_kind, "calendar_reference") != 0) continue;
        json_t *period = json_object_get(event, "period");
        json_int_t calendar_type, calendar_instance;
        if (!intval(period, "object_type", &calendar_type) ||
            calendar_type != OBJECT_CALENDAR ||
            !intval(period, "instance", &calendar_instance) ||
            calendar_instance < 0 || calendar_instance > BACNET_MAX_INSTANCE) {
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            json_decref(exception_events);
            json_decref(calendars);
            *kind = "read_schedule_error";
            return error_payload("INVALID_CALENDAR_REFERENCE",
                "Exception_Schedule references a non-Calendar BACnet object");
        }
        int already_read = 0;
        for (size_t i = 0u; i < json_array_size(calendars); ++i) {
            json_t *prior = json_array_get(calendars, i);
            if (json_integer_value(json_object_get(prior, "instance")) == calendar_instance)
                already_read = 1;
        }
        if (already_read) continue;

        raw_length = 0u;
        if (!read_object_property_raw(entry, OBJECT_CALENDAR,
                (uint32_t)calendar_instance, PROP_DATE_LIST, BACNET_ARRAY_ALL,
                (unsigned)timeout_value, raw, sizeof(raw), &raw_length)) {
            json_array_append_new(warnings, json_pack("{s:i,s:I,s:s}",
                "object_type", OBJECT_CALENDAR,
                "object_instance", calendar_instance,
                "status", "date_list_unavailable"));
            continue;
        }
        json_t *date_list = avic_bacnet_decode_calendar_date_list(raw, raw_length);
        if (!date_list) {
            json_array_append_new(warnings, json_pack("{s:i,s:I,s:s}",
                "object_type", OBJECT_CALENDAR,
                "object_instance", calendar_instance,
                "status", "date_list_malformed"));
            continue;
        }
        json_t *calendar_entry_count = json_object_get(date_list, "entry_count");
        if (!calendar_entry_count || !json_is_integer(calendar_entry_count) ||
            json_integer_value(calendar_entry_count) < 0 ||
            (size_t)json_integer_value(calendar_entry_count) >
                1024u - total_calendar_entries) {
            json_decref(date_list);
            json_array_append_new(warnings, json_pack("{s:i,s:I,s:s}",
                "object_type", OBJECT_CALENDAR,
                "object_instance", calendar_instance,
                "status", "calendar_entry_limit_exceeded"));
            continue;
        }
        total_calendar_entries += (size_t)json_integer_value(calendar_entry_count);
        json_t *calendar = json_object();
        int calendar_ok = calendar &&
            json_object_set_new(calendar, "object_type",
                json_integer(OBJECT_CALENDAR)) == 0 &&
            json_object_set_new(calendar, "instance",
                json_integer(calendar_instance)) == 0 &&
            json_object_set_new(calendar, "date_list", date_list) == 0;
        if (!calendar_ok || json_array_append_new(calendars, calendar) != 0) {
            if (calendar) json_decref(calendar);
            else json_decref(date_list);
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            json_decref(exception_events);
            json_decref(calendars);
            *kind = "read_schedule_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append Calendar import result");
        }
    }

    json_t *effective_period = NULL;
    raw_length = 0u;
    if (read_object_property_raw(entry, OBJECT_SCHEDULE,
            (uint32_t)object_instance_value, PROP_EFFECTIVE_PERIOD, BACNET_ARRAY_ALL,
            (unsigned)timeout_value, raw, sizeof(raw), &raw_length)) {
        effective_period = avic_bacnet_decode_effective_period(raw, raw_length);
    }
    if (!effective_period) {
        json_array_append_new(warnings, json_pack("{s:i,s:s}",
            "property_id", PROP_EFFECTIVE_PERIOD, "status", "unavailable_or_malformed"));
    }

    json_t *result = json_object();
    int result_ok = result &&
        json_object_set_new(result, "device_instance",
            json_integer(device_value)) == 0 &&
        json_object_set_new(result, "object_type",
            json_integer(OBJECT_SCHEDULE)) == 0 &&
        json_object_set_new(result, "object_instance",
            json_integer(object_instance_value)) == 0 &&
        json_object_set_new(result, "protocol_revision",
            json_integer(protocol_revision_value)) == 0 &&
        json_object_set_new(result, "schedule_kind",
            json_string(schedule_kind_text)) == 0 &&
        json_object_set_new(result, "present_value", present_value) == 0 &&
        json_object_set_new(result, "weekly_schedule", weekly_days) == 0 &&
        json_object_set_new(result, "exception_schedule", exception_events) == 0 &&
        json_object_set_new(result, "exception_schedule_count",
            json_integer((json_int_t)exception_count)) == 0 &&
        json_object_set_new(result, "calendars", calendars) == 0 &&
        json_object_set_new(result, "warnings", warnings) == 0 &&
        json_object_set_new(result, "complete",
            json_boolean(json_array_size(warnings) == 0u)) == 0;
    if (status_flags) {
        if (json_object_set_new(result, "status_flags", status_flags) != 0)
            result_ok = 0;
    } else {
        if (json_object_set_new(result, "status_flags", json_null()) != 0)
            result_ok = 0;
    }
    if (schedule_default) {
        if (json_object_set_new(result, "schedule_default", schedule_default) != 0)
            result_ok = 0;
    } else {
        if (json_object_set_new(result, "schedule_default", json_null()) != 0)
            result_ok = 0;
    }
    if (effective_period) {
        if (json_object_set_new(result, "effective_period", effective_period) != 0)
            result_ok = 0;
    } else {
        if (json_object_set_new(result, "effective_period", json_null()) != 0)
            result_ok = 0;
    }
    if (!result_ok) {
        if (result) json_decref(result);
        else {
            json_decref(present_value);
            if (status_flags) json_decref(status_flags);
            if (schedule_default) json_decref(schedule_default);
            json_decref(warnings);
            json_decref(weekly_days);
            json_decref(exception_events);
            json_decref(calendars);
            if (effective_period) json_decref(effective_period);
        }
        *kind = "read_schedule_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build Schedule import result");
    }

    *kind = "read_schedule_result";
    return result;
}

/* Stage 1 of Niagara Point Manager discovery: enumerate Device.Object_List.
 * Niagara treats an unreadable Object_List as a failed discovery job; never
 * publish a partial object inventory as a successful result. */

static int valid_poll_batch_keys(json_t *payload) {
    static const char *const allowed[] = {
        "device_instance", "items", "use_rpm", "timeout_ms"
    };
    return object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

static int valid_poll_batch_item(json_t *item) {
    static const char *const allowed[] = {
        "point_id", "object_type", "object_instance", "property_id", "array_index"
    };
    return json_is_object(item) &&
        object_has_only_keys(item, allowed, sizeof(allowed) / sizeof(allowed[0]));
}

/* One PollList is scoped to one remote Device Instance. Rust owns scheduling,
 * APDU adaptation and RPM capability; this command only executes the selected
 * transport strategy and returns one correlated result per requested point. */
static json_t *do_poll_batch(worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, timeout_value;
    json_t *items = json_object_get(payload, "items");
    json_t *use_rpm_json = json_object_get(payload, "use_rpm");
    if (!valid_poll_batch_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms ||
        !json_is_boolean(use_rpm_json) ||
        !json_is_array(items) || json_array_size(items) == 0u ||
        json_array_size(items) > BACNET_RPM_MAX_SPECS) {
        *kind = "poll_batch_error";
        return error_payload("INVALID_POLL_BATCH",
            "Expected one device_instance, bounded items, use_rpm and configured timeout_ms");
    }

    const discovery_entry_t *entry = NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "poll_batch_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "PollList requires one unambiguous BACnet source address");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict || entry->max_apdu == 0u) {
        *kind = "poll_batch_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "PollList requires a discovered device with a unique source address and APDU");
    }

    size_t count = json_array_size(items);
    for (size_t i = 0; i < count; ++i) {
        json_t *item = json_array_get(items, i);
        json_t *point_id = item ? json_object_get(item, "point_id") : NULL;
        json_int_t type, instance, property, array_index;
        if (!valid_poll_batch_item(item) ||
            !json_is_string(point_id) || json_string_length(point_id) == 0u ||
            json_string_length(point_id) > 128u ||
            !intval(item, "object_type", &type) ||
            type < 0 || type >= MAX_BACNET_OBJECT_TYPE ||
            !intval(item, "object_instance", &instance) ||
            instance < 0 || instance > BACNET_MAX_INSTANCE ||
            !intval(item, "property_id", &property) ||
            property < 0 || property >= MAX_BACNET_PROPERTY_ID ||
            !intval(item, "array_index", &array_index) ||
            array_index < 0 || (uint64_t)array_index > UINT32_MAX) {
            *kind = "poll_batch_error";
            return error_payload("INVALID_POLL_BATCH_ITEM",
                "Every PollList item requires point_id, valid object/property identifiers and array_index");
        }
        for (size_t j = 0; j < i; ++j) {
            json_t *prior = json_array_get(items, j);
            if (strcmp(json_string_value(point_id),
                    json_string_value(json_object_get(prior, "point_id"))) == 0) {
                *kind = "poll_batch_error";
                return error_payload("DUPLICATE_POLL_POINT",
                    "A PollList cannot contain the same point_id more than once");
            }
        }
    }

    json_t *rows = NULL;
    int use_rpm = json_is_true(use_rpm_json);
    if (use_rpm) {
        rpm_last_state = 0;
        rpm_last_error_class = rpm_last_error_code = rpm_last_abort_reason = rpm_last_reject_reason = 0u;
        rows = read_object_values_rpm_group(entry, items, 0u,
            (unsigned)count, (unsigned)timeout_value, 3);
        if (!rows) {
            json_t *failure = json_pack("{s:s,s:i,s:i,s:i,s:i,s:i}",
                "code", rpm_last_state == -4 ? "BACNET_REJECT" :
                    (rpm_last_state == -2 ? "BACNET_ERROR" :
                    (rpm_last_state == -3 ? "BACNET_ABORT" : "RPM_BATCH_FAILED")),
                "reject_reason", (int)rpm_last_reject_reason,
                "error_class", (int)rpm_last_error_class,
                "error_code", (int)rpm_last_error_code,
                "abort_reason", (int)rpm_last_abort_reason,
                "protocol_state", rpm_last_state);
            *kind = "poll_batch_error";
            return failure ? failure : error_payload("RPM_BATCH_FAILED",
                "ReadPropertyMultiple did not return a valid PollList response");
        }
    }

    json_t *results = json_array();
    if (!results) {
        if (rows) json_decref(rows);
        *kind = "poll_batch_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate PollList result");
    }

    for (size_t i = 0; i < count; ++i) {
        json_t *item = json_array_get(items, i);
        json_int_t type = json_integer_value(json_object_get(item, "object_type"));
        json_int_t instance = json_integer_value(json_object_get(item, "object_instance"));
        json_int_t property = json_integer_value(json_object_get(item, "property_id"));
        json_int_t array_index = json_integer_value(json_object_get(item, "array_index"));
        const char *point_id = json_string_value(json_object_get(item, "point_id"));
        json_t *typed = NULL;
        json_t *row = NULL;
        const char *status = "success";
        int delivery = 0;
        unsigned raw_length = 0u;

        if (rows) {
            json_t *rpm_row = json_array_get(rows, i);
            json_t *rpm_status = rpm_row ? json_object_get(rpm_row, "status") : NULL;
            json_t *rpm_value = rpm_row ? json_object_get(rpm_row, "typed_value") : NULL;
            if (json_is_string(rpm_status) &&
                strcmp(json_string_value(rpm_status), "success") == 0 && rpm_value) {
                typed = json_deep_copy(rpm_value);
                json_t *length_json = json_object_get(rpm_row, "application_data_length");
                raw_length = json_is_integer(length_json) &&
                    json_integer_value(length_json) > 0
                    ? (unsigned)json_integer_value(length_json) : 0u;
                if (!typed) status = "decode_error";
            } else {
                status = "property_error";
            }
        } else {
            uint8_t raw[MAX_VALUE_BYTES];
            size_t length = 0u;
            if (read_object_property_raw(entry, (uint32_t)type, (uint32_t)instance,
                    (uint32_t)property, (BACNET_ARRAY_INDEX)(uint32_t)array_index,
                    (unsigned)timeout_value, raw, sizeof(raw), &length)) {
                typed = avic_bacnet_decode_application_value_or_sequence(raw, length);
                raw_length = (unsigned)length;
                if (!typed) status = "decode_error";
            } else {
                status = "read_error";
            }
        }

        if (typed) {
            delivery = avic_bacnet_telemetry_publish_read(w->telemetry,
                (uint32_t)device_value, (uint32_t)type, (uint32_t)instance,
                (uint32_t)property, (uint32_t)array_index, typed, 0u);
            if (delivery < 0) status = "telemetry_error";
        }

        row = json_pack("{s:s,s:s,s:i,s:I,s:i,s:I,s:s,s:i}",
            "point_id", point_id,
            "status", status,
            "object_type", (int)type,
            "object_instance", (json_int_t)instance,
            "property_id", (int)property,
            "array_index", (json_int_t)array_index,
            "telemetry_delivery", delivery == 1 ? "ingress_admitted" :
                (delivery == 2 ? "disabled" : "unmapped"),
            "application_data_length", (int)raw_length);
        if (row && typed && json_object_set(row, "typed_value", typed) != 0) {
            json_decref(row);
            row = NULL;
        }
        if (row && rows) {
            json_t *rpm_row = json_array_get(rows, i);
            json_t *error_class = rpm_row ? json_object_get(rpm_row, "error_class") : NULL;
            json_t *error_code = rpm_row ? json_object_get(rpm_row, "error_code") : NULL;
            if (error_class) json_object_set(row, "error_class", error_class);
            if (error_code) json_object_set(row, "error_code", error_code);
        }
        if (!row || json_array_append_new(results, row) != 0) {
            if (row) json_decref(row);
            if (typed) json_decref(typed);
            if (rows) json_decref(rows);
            json_decref(results);
            *kind = "poll_batch_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append PollList point result");
        }
        if (typed) json_decref(typed);
    }
    if (rows) json_decref(rows);

    json_t *result = json_pack("{s:i,s:I,s:b,s:o}",
        "device_instance", (int)device_value,
        "item_count", (json_int_t)count,
        "used_rpm", use_rpm,
        "items", results);
    if (!result) {
        json_decref(results);
        *kind = "poll_batch_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build PollList response");
    }
    *kind = "poll_batch_result";
    return result;
}

static json_t *do_enumerate_point_objects(worker_t *w, json_t *payload,
                                          const char **kind)
{
    json_int_t device_value, timeout_value;
    if (!valid_point_object_enumeration_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "point_object_enumeration_error";
        return error_payload("INVALID_POINT_DISCOVERY",
            "Expected a discovered device_instance and the configured timeout_ms");
    }

    const discovery_entry_t *entry = NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "point_object_enumeration_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "The discovered Device Instance has conflicting BACnet source addresses");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "point_object_enumeration_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Point discovery requires one unambiguous I-Am source address for the Device Instance");
    }

    /* Niagara chooses the normal Learn RPM path from the Device object's
     * Protocol_Services_Supported bit string. Service bit numbers are zero-based. */
    json_t *services_value = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_PROTOCOL_SERVICES_SUPPORTED,
        BACNET_ARRAY_ALL, (unsigned)timeout_value);
    json_t *services_bits = services_value
        ? json_object_get(services_value, "value") : NULL;
    int rpm_supported = 0;
    if (json_is_array(services_bits) &&
        json_array_size(services_bits) > SERVICE_SUPPORTED_READ_PROP_MULTIPLE) {
        json_t *rpm_bit = json_array_get(services_bits,
            SERVICE_SUPPORTED_READ_PROP_MULTIPLE);
        rpm_supported = json_is_true(rpm_bit);
    }
    if (services_value) json_decref(services_value);

    json_t *count_value = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_OBJECT_LIST, 0u, (unsigned)timeout_value);
    json_t *count_json = count_value ? json_object_get(count_value, "value") : NULL;
    if (!count_value || !json_is_integer(count_json)) {
        if (count_value) json_decref(count_value);
        *kind = "point_object_enumeration_error";
        return error_payload("OBJECT_LIST_COUNT_READ_FAILED",
            "Niagara Point Manager requires a valid Device Object_List array count");
    }
    json_int_t object_count_value = json_integer_value(count_json);
    json_decref(count_value);
    if (object_count_value < 1 || object_count_value > 4096) {
        *kind = "point_object_enumeration_error";
        return error_payload("OBJECT_LIST_COUNT_OUT_OF_RANGE",
            "Device Object_List count must be between 1 and the bounded 4096-object worker limit");
    }

    json_t *objects = json_array();
    if (!objects) {
        *kind = "point_object_enumeration_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate BACnet Object_List result");
    }
    for (json_int_t index = 1; index <= object_count_value; ++index) {
        json_t *object_value = read_object_property(entry, OBJECT_DEVICE,
            entry->device_instance, PROP_OBJECT_LIST,
            (BACNET_ARRAY_INDEX)index, (unsigned)timeout_value);
        json_t *identifier = object_value ? json_object_get(object_value, "value") : NULL;
        json_t *type_value = json_is_object(identifier)
            ? json_object_get(identifier, "object_type") : NULL;
        json_t *instance_value = json_is_object(identifier)
            ? json_object_get(identifier, "instance") : NULL;
        if (!object_value || !json_is_integer(type_value) ||
            !json_is_integer(instance_value) ||
            json_integer_value(type_value) < 0 ||
            json_integer_value(type_value) >= MAX_BACNET_OBJECT_TYPE ||
            json_integer_value(instance_value) < 0 ||
            json_integer_value(instance_value) > BACNET_MAX_INSTANCE) {
            if (object_value) json_decref(object_value);
            json_decref(objects);
            *kind = "point_object_enumeration_error";
            return json_pack("{s:s,s:I,s:I}",
                "code", "OBJECT_LIST_ELEMENT_READ_FAILED",
                "array_index", (json_int_t)index,
                "object_count", object_count_value);
        }
        json_t *item = json_object();
        int item_ok = item != NULL;
        if (item_ok) item_ok = json_object_set_new(item, "object_type",
            json_integer(json_integer_value(type_value))) == 0;
        if (item_ok) item_ok = json_object_set_new(item, "object_instance",
            json_integer(json_integer_value(instance_value))) == 0;
        if (item_ok) item_ok = json_object_set_new(item, "array_index",
            json_integer(index)) == 0;
        if (item_ok) {
            item_ok = json_object_set_new(item, "typed_value", object_value) == 0;
            object_value = NULL; /* set_new consumes the reference */
        }
        if (object_value) json_decref(object_value);
        if (!item_ok || json_array_append(objects, item) != 0) {
            if (item) json_decref(item);
            json_decref(objects);
            *kind = "point_object_enumeration_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet Object_List element");
        }
        json_decref(item);
    }

    json_t *result = json_object();
    int segmentation_transmit_supported =
        entry->segmentation == SEGMENTATION_BOTH ||
        entry->segmentation == SEGMENTATION_TRANSMIT;
    avic_bacnet_rpm_plan rpm_plan;
    if (!avic_bacnet_rpm_plan_create(
            rpm_supported != 0, segmentation_transmit_supported != 0,
            MAX_APDU, entry->max_apdu, &rpm_plan)) {
        json_decref(objects);
        if (result) json_decref(result);
        *kind = "point_object_enumeration_error";
        return error_payload("INVALID_APDU_NEGOTIATION",
            "BACnet local and remote maximum APDU values must be non-zero");
    }
    const char *rpm_mode =
        rpm_plan.mode == AVIC_BACNET_RPM_INDIVIDUAL_READ_PROPERTY
            ? "individual_read_property"
            : (rpm_plan.mode == AVIC_BACNET_RPM_SEGMENTED_SINGLE_THEN_GROUPED
                ? "segmented_single_then_grouped" : "grouped");
    const char *object_name_strategy = "unavailable";
    json_t *object_names = read_object_names(entry, objects,
        rpm_supported, segmentation_transmit_supported, MAX_APDU,
        (unsigned)timeout_value, &object_name_strategy);
    if (!object_names) {
        json_decref(objects);
        if (result) json_decref(result);
        *kind = "point_object_enumeration_error";
        return error_payload("OBJECT_NAME_DISCOVERY_FAILED",
            "Niagara Object_Name phase could not produce a complete result set");
    }
    const char *required_properties_strategy = "unavailable";
    json_t *object_properties = read_learn_discovery_properties(entry, objects,
        rpm_supported, segmentation_transmit_supported, MAX_APDU,
        (unsigned)timeout_value, &required_properties_strategy);
    if (!object_properties) {
        json_decref(object_names);
        json_decref(objects);
        if (result) json_decref(result);
        *kind = "point_object_enumeration_error";
        return error_payload("REQUIRED_PROPERTY_DISCOVERY_FAILED",
            "Niagara required-property Learn phase could not produce a complete result set");
    }
    if (!result ||
        json_object_set_new(result, "stage", json_string("object_list")) != 0 ||
        json_object_set_new(result, "device_instance", json_integer(device_value)) != 0 ||
        json_object_set_new(result, "object_count", json_integer(object_count_value)) != 0 ||
        json_object_set_new(result, "objects", objects) != 0 ||
        json_object_set_new(result, "read_property_multiple_supported",
            json_boolean(rpm_supported)) != 0 ||
        json_object_set_new(result, "segmentation_transmit_supported",
            json_boolean(segmentation_transmit_supported)) != 0 ||
        json_object_set_new(result, "remote_max_apdu",
            json_integer(entry->max_apdu)) != 0 ||
        json_object_set_new(result, "local_max_apdu",
            json_integer(MAX_APDU)) != 0 ||
        json_object_set_new(result, "negotiated_max_apdu",
            json_integer(rpm_plan.negotiated_max_apdu)) != 0 ||
        json_object_set_new(result, "rpm_initial_group_size",
            json_integer(rpm_plan.initial_group_size)) != 0 ||
        json_object_set_new(result, "rpm_plan_mode", json_string(rpm_mode)) != 0 ||
        json_object_set_new(result, "object_name_strategy",
            json_string(object_name_strategy)) != 0 ||
        json_object_set_new(result, "object_names", object_names) != 0 ||
        json_object_set_new(result, "learn_properties_strategy",
            json_string(required_properties_strategy)) != 0 ||
        json_object_set_new(result, "object_properties", object_properties) != 0 ||
        json_object_set_new(result, "complete", json_true()) != 0) {
        if (result) json_decref(result);
        else json_decref(objects);
        *kind = "point_object_enumeration_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build complete BACnet Object_List result");
    }
    *kind = "point_object_enumeration_result";
    return result;
}

/* Selected-point Discover: Niagara first requests property ALL (8) through
 * RPM. If the device rejects ALL or returns property 8, use XML r=true
 * required-property IDs individually. */
static json_t *do_discover_point_properties(
    worker_t *w, json_t *payload, const char **kind)
{
    json_int_t device_value, type_value, instance_value, timeout_value;
    if (!valid_point_property_discovery_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_type", &type_value) ||
        type_value < 0 || type_value >= MAX_BACNET_OBJECT_TYPE ||
        !intval(payload, "object_instance", &instance_value) ||
        instance_value < 0 || instance_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "point_property_discovery_error";
        return error_payload("INVALID_POINT_PROPERTY_DISCOVERY",
            "Expected device_instance, object_type, object_instance and configured timeout_ms");
    }

    const avic_bacnet_object_type_metadata *metadata =
        avic_bacnet_object_type_metadata_find((uint32_t)type_value);
    if (!metadata || metadata->required_property_count == 0u) {
        *kind = "point_property_discovery_error";
        return error_payload("OBJECT_TYPE_METADATA_NOT_FOUND",
            "Niagara required-property metadata is unavailable for this BACnet object type");
    }

    const discovery_entry_t *entry = NULL;
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (entry) {
                *kind = "point_property_discovery_error";
                return error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "The discovered Device Instance has conflicting BACnet source addresses");
            }
            entry = &discovery_entries[i];
        }
    }
    if (!entry || entry->address_conflict) {
        *kind = "point_property_discovery_error";
        return error_payload("DEVICE_NOT_UNIQUE",
            "Selected-point discovery requires one unambiguous I-Am source address");
    }

    json_t *services_value = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_PROTOCOL_SERVICES_SUPPORTED,
        BACNET_ARRAY_ALL, (unsigned)timeout_value);
    json_t *services_bits = services_value
        ? json_object_get(services_value, "value") : NULL;
    int rpm_supported = 0;
    if (json_is_array(services_bits) &&
        json_array_size(services_bits) > SERVICE_SUPPORTED_READ_PROP_MULTIPLE) {
        rpm_supported = json_is_true(json_array_get(
            services_bits, SERVICE_SUPPORTED_READ_PROP_MULTIPLE));
    }
    if (services_value) json_decref(services_value);

    json_t *properties = NULL;
    const char *strategy = "required_property_read_property";
    if (rpm_supported) {
        properties = read_object_all_properties_rpm(
            entry, (uint32_t)type_value, (uint32_t)instance_value,
            (unsigned)timeout_value);
        if (properties) strategy = "rpm_all";
        else strategy = "required_property_read_property_fallback";
    } else {
        strategy = "required_property_read_property";
    }

    if (!properties) {
        properties = json_array();
        if (!properties) {
            *kind = "point_property_discovery_error";
            return error_payload("OUT_OF_MEMORY", "Unable to allocate point property result");
        }
        for (size_t i = 0; i < metadata->required_property_count; ++i) {
            uint32_t property_id = metadata->required_property_ids[i];
            int duplicate = 0;
            for (size_t j = 0; j < i; ++j) {
                if (metadata->required_property_ids[j] == property_id) {
                    duplicate = 1;
                    break;
                }
            }
            if (duplicate) continue;
            json_t *value = read_object_property(entry, (uint32_t)type_value,
                (uint32_t)instance_value, property_id, BACNET_ARRAY_ALL,
                (unsigned)timeout_value);
            json_t *object = json_pack("{s:i,s:I}",
                "object_type", (int)type_value,
                "object_instance", instance_value);
            json_t *record = json_pack("{s:o,s:i,s:I,s:s}",
                "object", object,
                "property_id", (int)property_id,
                "array_index", (json_int_t)BACNET_ARRAY_ALL,
                "status", value ? "success" : "read_error");
            if (record && value) {
                if (json_object_set_new(record, "typed_value", value) != 0) {
                    json_decref(record);
                    json_decref(properties);
                    *kind = "point_property_discovery_error";
                    return error_payload("OUT_OF_MEMORY", "Unable to append typed property value");
                }
            } else if (value) {
                json_decref(value);
            }
            if (!record || json_array_append(properties, record) != 0) {
                if (record) json_decref(record);
                json_decref(properties);
                *kind = "point_property_discovery_error";
                return error_payload("OUT_OF_MEMORY", "Unable to append required property row");
            }
            json_decref(record);
        }
    }

    /* Enrich every returned property with the exact Niagara PropertyInfo
     * contract (ASN type, Niagara type, facet flag/control, enum and array
     * metadata). This is metadata only; it never changes the wire value. */
    for (size_t i = 0; i < json_array_size(properties); ++i) {
        json_t *record = json_array_get(properties, i);
        json_t *property_id_value = json_object_get(record, "property_id");
        if (!json_is_integer(property_id_value)) continue;
        json_int_t property_id = json_integer_value(property_id_value);
        if (property_id < 0) continue;
        const avic_bacnet_property_metadata *property_metadata =
            avic_bacnet_property_metadata_find((uint32_t)type_value,
                (uint32_t)property_id);
        if (!property_metadata) continue;
        json_t *metadata_row = json_pack("{s:s,s:i,s:s,s:b,s:b,s:b,s:s,s:i,s:b,s:s,s:i}",
            "name", property_metadata->name,
            "asn_type", property_metadata->asn_type,
            "niagara_type", property_metadata->type,
            "required", property_metadata->required != 0u,
            "extensible", property_metadata->extensible != 0u,
            "facet", property_metadata->facet != 0u,
            "facet_control", property_metadata->facet_control,
            "array_size", property_metadata->array_size,
            "is_array", property_metadata->asn_type == -2,
            "bit_string_name", property_metadata->bit_string_name,
            "priority", property_metadata->priority);
        if (!metadata_row ||
            json_object_set_new(record, "property_metadata", metadata_row) != 0) {
            if (metadata_row) json_decref(metadata_row);
            json_decref(properties);
            *kind = "point_property_discovery_error";
            return error_payload("OUT_OF_MEMORY",
                "Unable to attach Niagara PropertyInfo metadata");
        }
        json_object_set_new(record, "facet_eligible",
            json_boolean(strcmp(property_metadata->facet_control, "no") != 0));
    }

    json_t *result = json_pack("{s:i,s:I,s:s,s:o,s:s}",
        "object_type", (int)type_value,
        "object_instance", instance_value,
        "metadata_name", metadata->name,
        "properties", properties,
        "strategy", strategy);
    if (!result) {
        json_decref(properties);
        *kind = "point_property_discovery_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build selected-point Discover result");
    }
    *kind = "point_property_discovery_result";
    return result;
}


typedef struct {
    uint32_t property_id;
    const char *name;
} bacnet_facet_property_t;

static size_t bacnet_facet_properties_for_type(
    uint32_t object_type, bacnet_facet_property_t properties[4])
{
    static const bacnet_facet_property_t analog[] = {
        {106u, "resolution"}, {69u, "min"}, {65u, "max"}, {117u, "units"}
    };
    static const bacnet_facet_property_t binary[] = {
        {4u, "trueText"}, {46u, "falseText"}
    };
    static const bacnet_facet_property_t multistate[] = {
        {110u, "stateText"}
    };
    const bacnet_facet_property_t *source = NULL;
    size_t count = 0u;
    switch (object_type) {
        case 0u: case 1u: case 2u: case 45u: case 46u: case 48u:
            source = analog; count = sizeof(analog) / sizeof(analog[0]); break;
        case 3u: case 4u: case 5u:
            source = binary; count = sizeof(binary) / sizeof(binary[0]); break;
        case 13u: case 14u: case 19u:
            source = multistate; count = sizeof(multistate) / sizeof(multistate[0]); break;
        default: return 0u;
    }
    memcpy(properties, source, count * sizeof(*properties));
    return count;
}

/* Shared target validation for Niagara's separate Discover Facets and
 * Check Priority Array actions. */
static int resolve_point_target(
    worker_t *w, json_t *payload, const char **kind,
    const discovery_entry_t **entry, uint32_t *object_type,
    uint32_t *object_instance, unsigned *timeout_ms, json_t **error)
{
    json_int_t device_value, type_value, instance_value, timeout_value;
    *entry = NULL;
    *error = NULL;
    if (!valid_point_property_discovery_keys(payload) ||
        !intval(payload, "device_instance", &device_value) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "object_type", &type_value) ||
        type_value < 0 || type_value >= MAX_BACNET_OBJECT_TYPE ||
        !intval(payload, "object_instance", &instance_value) ||
        instance_value < 0 || instance_value > BACNET_MAX_INSTANCE ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "point_property_discovery_error";
        *error = error_payload("INVALID_POINT_PROPERTY_DISCOVERY",
            "Expected device_instance, object_type, object_instance and configured timeout_ms");
        return 0;
    }
    for (unsigned i = 0; i < discovery_count; ++i) {
        if (discovery_entries[i].device_instance == (uint32_t)device_value) {
            if (*entry) {
                *kind = "point_property_discovery_error";
                *error = error_payload("AMBIGUOUS_DEVICE_INSTANCE",
                    "The discovered Device Instance has conflicting BACnet source addresses");
                return 0;
            }
            *entry = &discovery_entries[i];
        }
    }
    if (!*entry || (*entry)->address_conflict) {
        *kind = "point_property_discovery_error";
        *error = error_payload("DEVICE_NOT_UNIQUE",
            "Selected-point discovery requires one unambiguous I-Am source address");
        return 0;
    }
    *object_type = (uint32_t)type_value;
    *object_instance = (uint32_t)instance_value;
    *timeout_ms = (unsigned)timeout_value;
    return 1;
}

static uint32_t next_history_sequence(uint32_t sequence)
{
    return sequence == UINT32_MAX ? 1u : sequence + 1u;
}

static json_t *history_record_json(const BACNET_LOG_RECORD *record,
                                    uint32_t sequence)
{
    if (!record) return NULL;
    json_t *datum = NULL;
    switch (record->tag) {
        case 0: datum = json_integer(record->log_datum.log_status); break;
        case 1: datum = json_boolean(record->log_datum.boolean_value != 0u); break;
        case 2:
            if (isfinite(record->log_datum.real_value))
                datum = json_real(record->log_datum.real_value);
            break;
        case 3: datum = json_integer((json_int_t)record->log_datum.enumerated_value); break;
        case 4: datum = json_integer((json_int_t)record->log_datum.unsigned_value); break;
        case 5: datum = json_integer((json_int_t)record->log_datum.integer_value); break;
        case 6: {
            datum = json_array();
            if (datum) {
                for (uint8_t bit = 0; bit < record->log_datum.bitstring_value.bits_used; ++bit) {
                    unsigned byte_index = bit / 8u;
                    unsigned bit_index = bit % 8u;
                    int set = byte_index < BACNET_LOG_DATUM_BITSTRING_BYTES_MAX &&
                        (record->log_datum.bitstring_value.value[byte_index] &
                            (uint8_t)(0x80u >> bit_index)) != 0u;
                    if (json_array_append_new(datum, json_boolean(set)) != 0) {
                        json_decref(datum);
                        datum = NULL;
                        break;
                    }
                }
            }
            break;
        }
        case 7: datum = json_null(); break;
        case 8:
            datum = json_pack("{s:i,s:i}",
                "error_class", (int)record->log_datum.failure.error_class,
                "error_code", (int)record->log_datum.failure.error_code);
            break;
        case 9:
            if (isfinite(record->log_datum.time_change))
                datum = json_real(record->log_datum.time_change);
            break;
        case 10:
            datum = json_pack("{s:s}", "unsupported", "BACnet Log Datum ANY");
            break;
        default: break;
    }
    if (!datum) return NULL;
    json_t *timestamp = json_pack("{s:i,s:i,s:i,s:i,s:i,s:i,s:i,s:i}",
        "year", (int)record->timestamp.date.year,
        "month", (int)record->timestamp.date.month,
        "day", (int)record->timestamp.date.day,
        "weekday", (int)record->timestamp.date.wday,
        "hour", (int)record->timestamp.time.hour,
        "minute", (int)record->timestamp.time.min,
        "second", (int)record->timestamp.time.sec,
        "hundredths", (int)record->timestamp.time.hundredths);
    json_t *result = json_pack("{s:I,s:i,s:i,s:o,s:o}",
        "sequence", (json_int_t)sequence,
        "datum_tag", (int)record->tag,
        "status_flags", (int)record->status_flags,
        "timestamp", timestamp,
        "value", datum);
    if (!result) {
        if (timestamp) json_decref(timestamp);
        if (datum) json_decref(datum);
    }
    return result;
}

static int parse_history_reference_time(json_t *value, BACNET_DATE_TIME *out)
{
    static const char *const allowed[] = {
        "year", "month", "day", "hour", "minute", "second", "hundredths"
    };
    json_int_t year, month, day, hour, minute, second, hundredths;
    if (!out || !object_has_only_keys(value, allowed,
            sizeof(allowed) / sizeof(allowed[0])) ||
        !intval(value, "year", &year) ||
        !intval(value, "month", &month) ||
        !intval(value, "day", &day) ||
        !intval(value, "hour", &hour) ||
        !intval(value, "minute", &minute) ||
        !intval(value, "second", &second) ||
        !intval(value, "hundredths", &hundredths) ||
        year < 1900 || year > 2155 ||
        month < 1 || month > 12 ||
        day < 1 || day > 31 ||
        hour < 0 || hour > 23 ||
        minute < 0 || minute > 59 ||
        second < 0 || second > 59 ||
        hundredths < 0 || hundredths > 99) {
        return 0;
    }
    datetime_set_values(out, (uint16_t)year, (uint8_t)month, (uint8_t)day,
        (uint8_t)hour, (uint8_t)minute, (uint8_t)second,
        (uint8_t)hundredths);
    return datetime_is_valid(&out->date, &out->time) ? 1 : 0;
}

static json_t *do_read_history(worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_int_t device_value, type_value, instance_value, first_value, count_value, timeout_value;
    static const char *const allowed[] = {
        "device_instance", "object_type", "object_instance",
        "first_sequence", "count", "timeout_ms", "range_mode", "reference_time"
    };
    json_t *error = NULL;
    json_t *mode_json = json_object_get(payload, "range_mode");
    json_t *reference_json = json_object_get(payload, "reference_time");
    const char *range_mode = json_is_string(mode_json)
        ? json_string_value(mode_json) : "sequence";
    int by_reference_time = range_mode && strcmp(range_mode, "time") == 0;
    BACNET_DATE_TIME reference_time = { 0 };
    if (!object_has_only_keys(payload, allowed, sizeof(allowed) / sizeof(allowed[0])) ||
        !intval(payload, "device_instance", &device_value) ||
        !intval(payload, "object_type", &type_value) ||
        !intval(payload, "object_instance", &instance_value) ||
        !intval(payload, "first_sequence", &first_value) ||
        !intval(payload, "count", &count_value) ||
        !intval(payload, "timeout_ms", &timeout_value) ||
        (mode_json != NULL && !json_is_string(mode_json)) ||
        (range_mode && strcmp(range_mode, "sequence") != 0 && !by_reference_time) ||
        (by_reference_time
            ? !parse_history_reference_time(reference_json, &reference_time)
            : (reference_json != NULL &&
                !parse_history_reference_time(reference_json, &reference_time))) ||
        device_value < 0 || device_value > BACNET_MAX_INSTANCE ||
        (type_value != 20 && type_value != 27) ||
        instance_value < 0 || instance_value > BACNET_MAX_INSTANCE ||
        first_value < 1 || (uint64_t)first_value > UINT32_MAX ||
        count_value < 1 || count_value > 512 ||
        timeout_value < 100 || timeout_value > 30000 ||
        (unsigned)timeout_value != w->timeout_ms) {
        *kind = "history_read_error";
        return error_payload("INVALID_HISTORY_RANGE",
            "ReadRange requires TrendLog/TrendLogMultiple, a valid sequence fallback cursor, a valid optional reference-time range, 1..512 records and configured timeout");
    }

    json_t *target_payload = json_pack("{s:I,s:i,s:I,s:i}",
        "device_instance", device_value,
        "object_type", (int)type_value,
        "object_instance", instance_value,
        "timeout_ms", timeout_value);
    if (!target_payload) {
        *kind = "history_read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate history target scope");
    }
    int target_ok = resolve_point_target(w, target_payload, kind, &entry,
        &object_type, &object_instance, &timeout_ms, &error);
    json_decref(target_payload);
    if (!target_ok) {
        *kind = "history_read_error";
        return error;
    }

    history_target = entry->source;
    expected_history_object_type = object_type;
    expected_history_object_instance = object_instance;
    expected_history_item_limit = (uint32_t)count_value;
    requested_history_first_sequence = (uint32_t)first_value;
    history_first_sequence_fallback = 0;
    expected_history_by_time = by_reference_time;
    history_invoke_id = 0;
    history_state = 0;
    history_data_length = 0u;
    history_first_sequence = 0u;
    history_item_count = 0u;
    history_error_class = history_error_code = 0u;
    history_abort_reason = history_reject_reason = 0u;
    address_add(entry->device_instance,
        entry->max_apdu ? entry->max_apdu : MAX_APDU, &entry->source);
    address_set_device_TTL(entry->device_instance, 0u, true);

    BACNET_READ_RANGE_DATA request = { 0 };
    request.object_type = (BACNET_OBJECT_TYPE)object_type;
    request.object_instance = object_instance;
    request.object_property = PROP_LOG_BUFFER;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = by_reference_time ? RR_BY_TIME : RR_BY_SEQUENCE;
    if (by_reference_time) {
        request.Range.RefTime = reference_time;
    } else {
        request.Range.RefSeqNum = (uint32_t)first_value;
    }
    request.Count = (int32_t)count_value;
    history_invoke_id = Send_ReadRange_Request(entry->device_instance, &request);
    if (!history_invoke_id) {
        *kind = "history_read_error";
        return error_payload("READ_RANGE_SEND_FAILED",
            "BACnet stack could not allocate or send ReadRange");
    }

    uint64_t start_ms = 0, previous_ms = 0, now_ms = 0, maintenance_ms = 0;
    if (!monotonic_milliseconds(&start_ms)) {
        history_state = -6;
    } else {
        previous_ms = start_ms;
        while (history_state == 0) {
            if (!monotonic_milliseconds(&now_ms) ||
                now_ms < start_ms || now_ms < previous_ms) {
                history_state = -6;
                break;
            }
            uint64_t elapsed = now_ms - start_ms;
            if (elapsed >= (uint64_t)timeout_ms) break;
            uint64_t remaining = (uint64_t)timeout_ms - elapsed;
            uint16_t receive_timeout = (uint16_t)(remaining < 100u ? remaining : 100u);
            BACNET_ADDRESS source = { 0 };
            uint8_t rx[MAX_MPDU] = { 0 };
            uint16_t received = datalink_receive(&source, rx, MAX_MPDU, receive_timeout);
            if (received > 0) npdu_handler(&source, rx, received);
            if (!monotonic_milliseconds(&now_ms) || now_ms < previous_ms) {
                history_state = -6;
                break;
            }
            uint64_t delta_ms = now_ms - previous_ms;
            tsm_timer_milliseconds((uint16_t)(delta_ms > UINT16_MAX ? UINT16_MAX : delta_ms));
            maintenance_ms += delta_ms;
            while (maintenance_ms >= 1000u) {
                datalink_maintenance_timer(1u);
                maintenance_ms -= 1000u;
            }
            previous_ms = now_ms;
            if (tsm_invoke_id_failed(history_invoke_id) && history_state == 0)
                history_state = -5;
        }
    }

    if (history_state != 1) {
        if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
            tsm_free_invoke_id(history_invoke_id);
        history_invoke_id = 0;
        *kind = "history_read_error";
        if (history_state == -2)
            return json_pack("{s:s,s:i,s:i}", "code", "BACNET_ERROR",
                "error_class", (int)history_error_class,
                "error_code", (int)history_error_code);
        if (history_state == -3)
            return json_pack("{s:s,s:i}", "code", "BACNET_ABORT",
                "abort_reason", (int)history_abort_reason);
        if (history_state == -4)
            return json_pack("{s:s,s:i}", "code", "BACNET_REJECT",
                "reject_reason", (int)history_reject_reason);
        if (history_state == -6)
            return error_payload("MONOTONIC_CLOCK_FAILED", "Unable to maintain ReadRange deadline");
        if (history_state == -5)
            return error_payload("BACNET_TSM_TIMEOUT", "ReadRange transaction timed out in TSM");
        return error_payload("BACNET_TIMEOUT_OR_MALFORMED_ACK",
            "No valid ReadRange ACK before configured deadline");
    }

    json_t *records = json_array();
    if (!records) {
        if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
            tsm_free_invoke_id(history_invoke_id);
        history_invoke_id = 0;
        *kind = "history_read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate history records");
    }
    size_t offset = 0u;
    uint32_t decoded_count = 0u;
    uint32_t record_sequence = history_first_sequence;
    while (offset < history_data_length) {
        BACNET_LOG_RECORD record = { 0 };
        int consumed = bacnet_log_record_decode(
            history_data + offset, history_data_length - offset, &record);
        if (consumed <= 0 || (size_t)consumed > history_data_length - offset ||
            decoded_count >= history_item_count) {
            json_decref(records);
            if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
                tsm_free_invoke_id(history_invoke_id);
            history_invoke_id = 0;
            *kind = "history_read_error";
            return error_payload("LOG_RECORD_DECODE_FAILED",
                "ReadRange returned malformed BACnetLogRecord sequence");
        }
        json_t *row = history_record_json(&record, record_sequence);
        if (!row || json_array_append_new(records, row) != 0) {
            if (row) json_decref(row);
            json_decref(records);
            if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
                tsm_free_invoke_id(history_invoke_id);
            history_invoke_id = 0;
            *kind = "history_read_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append decoded history record");
        }
        offset += (size_t)consumed;
        decoded_count++;
        record_sequence = next_history_sequence(record_sequence);
    }
    if (history_invoke_id && !tsm_invoke_id_free(history_invoke_id))
        tsm_free_invoke_id(history_invoke_id);
    history_invoke_id = 0;
    if (decoded_count != history_item_count) {
        json_decref(records);
        *kind = "history_read_error";
        return error_payload("LOG_RECORD_COUNT_MISMATCH",
            "Decoded LogRecord count does not match ReadRange ItemCount");
    }
    int includes_last_item = bitstring_bit(&history_result_flags, 1);
    int more_items = bitstring_bit(&history_result_flags, 2);
    json_t *result = json_pack("{s:i,s:I,s:I,s:i,s:b,s:b,s:b,s:o}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "first_sequence", (json_int_t)history_first_sequence,
        "item_count", (int)history_item_count,
        "more_items", more_items != 0,
        "includes_last_item", includes_last_item != 0,
        "first_sequence_fallback", history_first_sequence_fallback != 0,
        "records", records);
    if (!result) {
        json_decref(records);
        *kind = "history_read_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build ReadRange result");
    }
    *kind = "history_read_result";
    return result;
}

static int probe_priority_array(
    const discovery_entry_t *entry, uint32_t object_type,
    uint32_t object_instance, unsigned timeout_ms)
{
    uint8_t raw[MAX_VALUE_BYTES];
    size_t raw_length = 0u;
    /* Niagara BacnetDiscoveryUtil.checkForPriorityArray reads the
     * Priority_Array length at array index 0; a whole-array read is not
     * behaviorally equivalent and may fail on devices with large arrays. */
    return read_object_property_raw(entry, object_type, object_instance,
        87u, 0u, timeout_ms,
        raw, sizeof(raw), &raw_length);
}


/* Niagara ARRAY -> ELEMENT expansion. Index zero is the array length;
 * element rows retain their one-based BACnet array index. Each element is
 * isolated so one inaccessible element does not erase its siblings. */
static json_t *do_discover_point_array_elements(
    worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_t *error = NULL;
    json_int_t property_value;
    if (!valid_point_array_discovery_keys(payload) ||
        !intval(payload, "property_id", &property_value) ||
        property_value < 0 || property_value >= MAX_BACNET_PROPERTY_ID) {
        *kind = "point_array_elements_error";
        return error_payload("INVALID_POINT_ARRAY_DISCOVERY",
            "Expected a bounded BACnet property_id for ARRAY expansion");
    }
    /* Keep the shared point-target validator strict: its schema intentionally
     * excludes property_id. Build the exact selected-point scope for it. */
    json_t *target_payload = json_object();
    if (!target_payload ||
        json_object_set(target_payload, "device_instance",
            json_object_get(payload, "device_instance")) != 0 ||
        json_object_set(target_payload, "object_type",
            json_object_get(payload, "object_type")) != 0 ||
        json_object_set(target_payload, "object_instance",
            json_object_get(payload, "object_instance")) != 0 ||
        json_object_set(target_payload, "timeout_ms",
            json_object_get(payload, "timeout_ms")) != 0) {
        if (target_payload) json_decref(target_payload);
        *kind = "point_array_elements_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build BACnet array target scope");
    }
    int target_ok = resolve_point_target(w, target_payload, kind, &entry,
        &object_type, &object_instance, &timeout_ms, &error);
    json_decref(target_payload);
    if (!target_ok) {
        *kind = "point_array_elements_error";
        return error;
    }

    const avic_bacnet_property_metadata *array_metadata =
        avic_bacnet_property_metadata_find(object_type, (uint32_t)property_value);
    if (!array_metadata || array_metadata->asn_type != -2) {
        *kind = "point_array_elements_error";
        return error_payload("PROPERTY_NOT_ARRAY",
            "Niagara PropertyInfo does not classify the selected property as an array");
    }

    json_t *length_value = read_object_property(entry, object_type,
        object_instance, (uint32_t)property_value, 0u, timeout_ms);
    json_t *length_json = length_value ? json_object_get(length_value, "value") : NULL;
    if (!json_is_integer(length_json) ||
        json_integer_value(length_json) < 0 ||
        json_integer_value(length_json) > 1024) {
        if (length_value) json_decref(length_value);
        *kind = "point_array_elements_error";
        return error_payload("ARRAY_LENGTH_UNAVAILABLE",
            "BACnet array index 0 did not return a bounded unsigned element count");
    }
    json_int_t count = json_integer_value(length_json);
    json_decref(length_value);
    if (array_metadata->array_size >= 0 &&
        count != (json_int_t)array_metadata->array_size) {
        *kind = "point_array_elements_error";
        return error_payload("ARRAY_LENGTH_METADATA_MISMATCH",
            "BACnet array length does not match the fixed Niagara PropertyInfo size");
    }

    json_t *elements = json_array();
    if (!elements) {
        *kind = "point_array_elements_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate BACnet array element rows");
    }

    /* ReadPropertyMultiple is used only when the device advertises the
     * service in Protocol_Services_Supported. A failed RPM request falls
     * back to individual ReadProperty requests, matching Niagara's strategy. */
    json_t *services = read_object_property(entry, OBJECT_DEVICE,
        entry->device_instance, PROP_PROTOCOL_SERVICES_SUPPORTED,
        BACNET_ARRAY_ALL, timeout_ms);
    json_t *service_bits = services ? json_object_get(services, "value") : NULL;
    int rpm_supported = json_is_array(service_bits) &&
        json_array_size(service_bits) > SERVICE_SUPPORTED_READ_PROP_MULTIPLE &&
        json_is_true(json_array_get(service_bits, SERVICE_SUPPORTED_READ_PROP_MULTIPLE));
    if (services) json_decref(services);

    json_t *rpm_objects = NULL;
    json_t *rpm_rows = NULL;
    if (rpm_supported && count > 0 &&
        count <= (json_int_t)BACNET_RPM_MAX_SPECS) {
        rpm_objects = json_array();
        if (rpm_objects) {
            for (json_int_t index = 1; index <= count; ++index) {
                json_t *spec = json_pack("{s:i,s:I,s:i,s:I}",
                    "object_type", (int)object_type,
                    "object_instance", (json_int_t)object_instance,
                    "property_id", (int)property_value,
                    "array_index", index);
                if (!spec || json_array_append_new(rpm_objects, spec) != 0) {
                    if (spec) json_decref(spec);
                    json_decref(rpm_objects);
                    rpm_objects = NULL;
                    break;
                }
            }
        }
        if (rpm_objects)
            rpm_rows = read_object_values_rpm_group(entry, rpm_objects,
                0u, (unsigned)count, timeout_ms, 3);
    }
    if (rpm_objects) json_decref(rpm_objects);
    int used_rpm = rpm_rows != NULL;

    for (json_int_t index = 1; index <= count; ++index) {
        json_t *value = NULL;
        const char *status = "read_error";
        if (rpm_rows) {
            json_t *rpm_row = json_array_get(rpm_rows, (size_t)(index - 1));
            json_t *typed = rpm_row ? json_object_get(rpm_row, "typed_value") : NULL;
            if (typed) {
                value = json_deep_copy(typed);
                status = value ? "success" : "decode_error";
            } else {
                status = "property_error";
            }
        } else {
            value = read_object_property(entry, object_type,
                object_instance, (uint32_t)property_value,
                (BACNET_ARRAY_INDEX)index, timeout_ms);
            if (value) status = "success";
        }
        json_t *row = json_pack("{s:i,s:I,s:i,s:s}",
            "object_type", (int)object_type,
            "object_instance", (json_int_t)object_instance,
            "array_index", index, "status", status);
        if (!row || (value &&
            json_object_set(row, "typed_value", value) != 0) ||
            json_array_append(elements, row) != 0) {
            if (row) json_decref(row);
            if (value) json_decref(value);
            if (rpm_rows) json_decref(rpm_rows);
            json_decref(elements);
            *kind = "point_array_elements_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet array element row");
        }
        if (value) json_decref(value);
        json_decref(row);
    }
    if (rpm_rows) json_decref(rpm_rows);
    const char *strategy = used_rpm ? "read_property_multiple" :
        (rpm_supported ? "read_property_fallback" : "read_property_per_element");
    json_t *result = json_pack("{s:i,s:I,s:i,s:I,s:o,s:s}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "property_id", (int)property_value,
        "element_count", count,
        "elements", elements,
        "strategy", strategy);
    if (!result) {
        json_decref(elements);
        *kind = "point_array_elements_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build BACnet array expansion result");
    }
    *kind = "point_array_elements_result";
    return result;
}

/* Mirrors BacnetDiscoveryUtil.getFacetProps/addFacet in bacnet-wb.jar.
 * Engineering units stay as the native enumerated ID until the Niagara
 * engineering-unit catalogue is ported; no guessed unit labels are emitted. */
static json_t *do_discover_point_facets(
    worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_t *error = NULL;
    if (!resolve_point_target(w, payload, kind, &entry,
            &object_type, &object_instance, &timeout_ms, &error)) return error;

    bacnet_facet_property_t facet_properties[4];
    size_t facet_count = bacnet_facet_properties_for_type(
        object_type, facet_properties);
    json_t *facets = json_array();
    if (!facets) {
        *kind = "point_facets_error";
        return error_payload("OUT_OF_MEMORY", "Unable to allocate facet result");
    }
    json_t *resolution_value = NULL;
    for (size_t i = 0; i < facet_count; ++i) {
        uint32_t property_id = facet_properties[i].property_id;
        json_t *value = read_object_property(entry, object_type,
            object_instance, property_id, BACNET_ARRAY_ALL, timeout_ms);
        json_t *record = json_pack("{s:s,s:i,s:s}",
            "name", facet_properties[i].name,
            "property_id", (int)property_id,
            "status", value ? "success" : "read_error");
        if (!record || (value &&
            json_object_set(record, "typed_value", value) != 0)) {
            if (record) json_decref(record);
            if (value) json_decref(value);
            json_decref(facets);
            *kind = "point_facets_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet facet property");
        }
        if (property_id == 106u && value) resolution_value = json_incref(value);
        if (json_array_append_new(facets, record) != 0) {
            if (value) json_decref(value);
            json_decref(facets);
            if (resolution_value) json_decref(resolution_value);
            *kind = "point_facets_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append BACnet facet row");
        }
        if (value) json_decref(value);
    }

    int has_priority_facet =
        object_type == 2u || object_type == 5u || object_type == 19u;
    if (has_priority_facet) {
        int priority_supported = probe_priority_array(
            entry, object_type, object_instance, timeout_ms);
        json_t *priority = json_pack("{s:s,s:i,s:s,s:b,s:b}",
            "name", "priPV", "property_id", 87,
            "status", "success", "value", priority_supported,
            "read_succeeded", priority_supported);
        if (!priority || json_array_append_new(facets, priority) != 0) {
            if (priority) json_decref(priority);
            json_decref(facets);
            *kind = "point_facets_error";
            return error_payload("OUT_OF_MEMORY", "Unable to append Priority_Array facet");
        }
    }

    if (resolution_value) {
        json_t *raw = json_object_get(resolution_value, "value");
        if (json_is_number(raw)) {
            double resolution = json_number_value(raw);
            if (resolution > 0.0 && isfinite(resolution)) {
                int precision = (int)ceil(-log10(resolution) - 1.0e-6);
                if (precision > 7) precision = 7;
                json_t *derived = json_pack("{s:s,s:i,s:s,s:i,s:b}",
                    "name", "precision", "source_property_id", 106,
                    "status", "success", "value", precision, "derived", 1);
                if (!derived || json_array_append_new(facets, derived) != 0) {
                    if (derived) json_decref(derived);
                    json_decref(resolution_value);
                    json_decref(facets);
                    *kind = "point_facets_error";
                    return error_payload("OUT_OF_MEMORY", "Unable to append derived precision facet");
                }
            }
        }
        json_decref(resolution_value);
    }

    json_t *result = json_pack("{s:i,s:I,s:o,s:i}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "facets", facets,
        "facet_property_count", (int)(facet_count + (has_priority_facet ? 1u : 0u)));
    if (!result) {
        json_decref(facets);
        *kind = "point_facets_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build BACnet facet result");
    }
    *kind = "point_facets_result";
    return result;
}

/* Niagara's checkForPriorityArray is a successful ReadProperty(87) probe;
 * it does not inspect the active priority slots. */
static json_t *do_check_point_priority_array(
    worker_t *w, json_t *payload, const char **kind)
{
    const discovery_entry_t *entry = NULL;
    uint32_t object_type = 0u, object_instance = 0u;
    unsigned timeout_ms = 0u;
    json_t *error = NULL;
    if (!resolve_point_target(w, payload, kind, &entry,
            &object_type, &object_instance, &timeout_ms, &error)) return error;
    int supported = probe_priority_array(
        entry, object_type, object_instance, timeout_ms);
    json_t *result = json_pack("{s:i,s:I,s:i,s:b,s:s}",
        "object_type", (int)object_type,
        "object_instance", (json_int_t)object_instance,
        "property_id", 87,
        "supported", supported,
        "strategy", "read_property_probe");
    if (!result) {
        *kind = "point_priority_array_error";
        return error_payload("OUT_OF_MEMORY", "Unable to build Priority_Array probe result");
    }
    *kind = "point_priority_array_result";
    return result;
}

static int valid_heartbeat_nonce(json_t *nonce) {
    if (!json_is_string(nonce)) return 0;
    const char *value=json_string_value(nonce);
    size_t length=json_string_length(nonce);
    if(!value||length==0||length>64||strlen(value)!=length)return 0;
    for(size_t i=0;i<length;i++){
        char ch=value[i];
        if(!((ch>='a'&&ch<='z')||(ch>='A'&&ch<='Z')||(ch>='0'&&ch<='9')||ch=='-'||ch=='_'))return 0;
    }
    return 1;
}
static int process(worker_t *w,json_t *r) {
    const char *kind=strval(r,"kind"),*contract=strval(r,"contract");
    json_int_t version,seq;json_t *p=json_object_get(r,"payload");
    if(!kind||!contract||strcmp(contract,"avic.driver.ipc")||!intval(r,"version",&version)||version!=1||
       !intval(r,"sequence",&seq)||seq<=0||!json_is_object(p)||!uuid_ok(strval(r,"message_id")))return 0;
    if(!w->initialized){if(strcmp(kind,"initialize")||!same_scope(w,r))return 0;w->initialized=1;}
    else if(!scope_ok(w,r))return 0;
    if (w->stopping) return 0;
    if ((uint64_t)seq <= w->incoming_sequence) return 0;
    w->incoming_sequence = (uint64_t)seq;
    const char *out_kind="error";json_t *out=NULL;
    if(!strcmp(kind,"initialize")){
        json_t *handshake_version=json_object_get(p,"handshake_version");
        if(!handshake_version){out_kind="initialized";out=json_pack("{s:s,s:i,s:s}","protocol","avic.driver.ipc","version",1,"worker_version","0.1.0");}
        else if(!json_is_integer(handshake_version)||json_integer_value(handshake_version)!=1){out=error_payload("UNSUPPORTED_HANDSHAKE","Unsupported Supervisor READY handshake version");}
        else{
            const char *driver_id=strval(p,"driver_id");
            if(!driver_id||strcmp(driver_id,"bacnet-ip"))out=error_payload("DRIVER_ID_MISMATCH","BACnet C Worker requires driver_id bacnet-ip");
            else{w->supervisor_handshake=1;out_kind="ready";out=json_pack("{s:s,s:s,s:s,s:o}",
                "driver_id",driver_id,"package_version","0.1.0","ipc_contract_version","1.0",
                "capabilities",json_pack("[s,s,s,s,s]","point.read","point.poll_batch","history.read","schedule.read","diagnostics.read"));}
        }
    }
    else if(!strcmp(kind,"heartbeat")){
        json_t *heartbeat_version=json_object_get(p,"heartbeat_version");
        json_t *nonce=json_object_get(p,"nonce");
        const char *nonce_value=valid_heartbeat_nonce(nonce)?json_string_value(nonce):NULL;
        if(!w->supervisor_handshake||!json_is_integer(heartbeat_version)||
           json_integer_value(heartbeat_version)!=1||!nonce_value)
            out=error_payload("INVALID_HEARTBEAT","Heartbeat requires negotiated READY and a bounded nonce");
        else{out_kind="heartbeat_ack";out=json_pack("{s:i,s:s}","heartbeat_version",1,"nonce",nonce_value);}
    }
    else if(!strcmp(kind,"configure")){
        if(w->started||has_secret(p)){out=error_payload("INVALID_CONFIGURATION","Worker running or secret field supplied");}
        else {const char *proto=strval(p,"protocol");const char *host=strval(p,"host");json_int_t port,local_port,dev,to;
            if(!valid_bacnet_ip_config_keys(p)||
               !proto||strcmp(proto,"bacnet-ip")||!host||strlen(host)>=sizeof(w->host)||
               !intval(p,"port",&port)||port<1||port>65535||
               !intval(p,"local_port",&local_port)||local_port<1||local_port>65535||
               !intval(p,"device_instance",&dev)||dev<0||dev>BACNET_MAX_INSTANCE||
               !intval(p,"timeout_ms",&to)||to<100||to>30000){
                out=error_payload("INVALID_CONFIGURATION","Expected bacnet-ip, IPv4 endpoint, remote port, local_port, device_instance and timeout_ms 100..30000");
            }else{BACNET_ADDRESS endpoint={0};
                if (!parse_ipv4(host,(unsigned)port,&endpoint)) {
                    out=error_payload("INVALID_CONFIGURATION","BACnet/IP host must be a valid IPv4 address");
                } else {
                    avic_bacnet_telemetry_publisher_destroy(w->telemetry);
                    w->telemetry = NULL;
                    int telemetry_configured = avic_bacnet_telemetry_publisher_configure(
                        &w->telemetry, p, w->worker_id, w->generation);
                    if (telemetry_configured < 0) {
                        out=error_payload("INVALID_DATA_PLANE_CONFIGURATION",
                            "Data Plane descriptor and point_bindings must be complete, unique and valid");
                    } else {
                        strcpy(w->host,host);w->port=(unsigned)port;w->local_port=(unsigned)local_port;w->device_instance=(unsigned)dev;w->timeout_ms=(unsigned)to;w->configured=1;
                        out_kind="configured";out=json_pack("{s:b,s:s,s:b}",
                            "configured",1,"protocol","bacnet-ip",
                            "telemetry_enabled",telemetry_configured == 1);
                    }
                }
            }
        }
    } else if(!strcmp(kind,"start")){
        if(!w->configured)out=error_payload("CONFIGURE_REQUIRED","Configure worker first");
        else if(!start_stack(w))out=error_payload("DATALINK_INIT_FAILED","BACnet/IP datalink initialization failed");
        else{w->started=1;out_kind="status";out=json_pack("{s:s,s:b}","state","RUNNING","write_supported",0);}
    } else if(!strcmp(kind,"discover")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover(w,p,&out_kind);
    } else if(!strcmp(kind,"read")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read(w,p,&out_kind);
    } else if(!strcmp(kind,"poll_batch")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_poll_batch(w,p,&out_kind);
    } else if(!strcmp(kind,"enumerate_point_objects")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_enumerate_point_objects(w,p,&out_kind);
    } else if(!strcmp(kind,"discover_point_properties")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover_point_properties(w,p,&out_kind);
    } else if(!strcmp(kind,"read_schedule")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read_schedule(w,p,&out_kind);
    } else if(!strcmp(kind,"read_history")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read_history(w,p,&out_kind);
    } else if(!strcmp(kind,"discover_point_array_elements")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover_point_array_elements(w,p,&out_kind);
    } else if(!strcmp(kind,"discover_point_facets")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_discover_point_facets(w,p,&out_kind);
    } else if(!strcmp(kind,"check_point_priority_array")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_check_point_priority_array(w,p,&out_kind);
    } else if(!strcmp(kind,"stop")){
        json_t *stop_version=json_object_get(p,"stop_version");
        const char *attempt_id=strval(p,"lifecycle_attempt_id");
        if(json_object_size(p)!=2||!json_is_integer(stop_version)||
           json_integer_value(stop_version)!=1||!uuid_ok(attempt_id)){
            out=error_payload("INVALID_STOP","STOP v1 requires exactly stop_version=1 and a UUID lifecycle_attempt_id");
        }else{
            if(w->started)stop_stack(w);
            w->started=0;
            w->stopping=1;
            out_kind="stop_ack";
            out=json_pack("{s:i,s:s}","stop_version",1,"lifecycle_attempt_id",attempt_id);
        }
    }
    else if(!strcmp(kind,"get_status")){out_kind="status";out=json_pack("{s:s,s:b,s:b}","state",w->started?"RUNNING":"STOPPED","configured",w->configured,"write_supported",0);}
    else if(!strcmp(kind,"shutdown"))out=error_payload("STOP_ACK_REQUIRED","Legacy uncorrelated shutdown is forbidden; use STOP v1");
    else if(!strcmp(kind,"write")||!strcmp(kind,"write_point"))out=error_payload("WRITE_DISABLED","BACnet C Worker v1 is read-only");
    else out=error_payload("UNKNOWN_COMMAND","Unsupported IPC command");
    if (!out) {
        fprintf(stderr, "BACnet C Worker: command %s produced no response payload\\n", kind);
        return 0;
    }
    json_t *reply = response(w, r, out_kind, out);
    if (!reply) {
        fprintf(stderr, "BACnet C Worker: command %s could not construct correlated response\\n", kind);
        return 0;
    }
    int ok = write_frame(reply);
    json_decref(reply);
    if (!ok) {
        fprintf(stderr, "BACnet C Worker: command %s could not write correlated response\\n", kind);
    }
    return ok;
}
int main(int argc,char **argv) {
    (void)argv;if(argc!=1)return 64;
#ifdef _WIN32
    if(_setmode(_fileno(stdin),_O_BINARY)==-1||_setmode(_fileno(stdout),_O_BINARY)==-1)return 4;
#endif
    worker_t w;memset(&w,0,sizeof(w));
    for(;;){json_t *r=NULL;int rc=read_frame(&r);if(rc==0)break;if(rc<0){if(w.started)stop_stack(&w);return 2;}
        int ok=process(&w,r);json_decref(r);if(!ok){if(w.started)stop_stack(&w);return 3;}}
    if (w.started) stop_stack(&w);
    return 0;
}
