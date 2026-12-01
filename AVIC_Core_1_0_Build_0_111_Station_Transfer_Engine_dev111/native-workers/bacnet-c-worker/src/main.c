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
#include <fcntl.h>
#include <io.h>
#include <rpc.h>
#else
#include <uuid/uuid.h>
#endif

#include "bacnet/bacdef.h"
#include "value_codec.h"
#include "bacnet/rp.h"
#include "bacnet/apdu.h"
#include "bacnet/basic/binding/address.h"
#include "bacnet/basic/object/device.h"
#include "bacnet/basic/service/h_iam.h"
#include "bacnet/basic/service/h_apdu.h"
#include "bacnet/basic/service/s_rp.h"
#include "bacnet/basic/tsm/tsm.h"
#include "bacnet/basic/sys/mstimer.h"
#include "bacnet/basic/npdu/h_npdu.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/datalink/dlenv.h"

#define MAX_FRAME (1024u * 1024u)
#define MAX_VALUE_BYTES 1024u

typedef struct {
    char installation_id[129], project_id[129], station_id[129];
    char driver_instance_id[129], worker_id[37];
    uint64_t generation, incoming_sequence, outgoing_sequence;
    int initialized, supervisor_handshake, configured, started;
    char host[64];
    unsigned port, local_port, device_instance, timeout_ms;
} worker_t;

static BACNET_ADDRESS read_target;
static uint8_t read_invoke_id;
static int read_state;
static uint8_t read_data[MAX_VALUE_BYTES];
static unsigned read_data_length;
static unsigned read_error_class, read_error_code, read_abort_reason, read_reject_reason;

static int utc_now(char out[32]) {
    struct timespec now;
    struct tm utc;
    time_t seconds;
    if (timespec_get(&now, TIME_UTC) != TIME_UTC) return 0;
    seconds = now.tv_sec;
#ifdef _WIN32
    if (gmtime_s(&utc, &seconds) != 0) return 0;
#else
    if (gmtime_r(&seconds, &utc) == NULL) return 0;
#endif
    if (strftime(out, 20, "%Y-%m-%dT%H:%M:%S", &utc) != 19) return 0;
    return snprintf(out + 19, 13, ".%03ldZ", (long)(now.tv_nsec / 1000000L)) == 5;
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
    if (!body) return 0;
    size_t n = strlen(body);
    if (!n || n > MAX_FRAME) { free(body); return 0; }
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
static int valid_utc_timestamp(const char *value) {
    size_t length;
    if (!value) return 0;
    length = strlen(value);
    if (length < 20 || value[length - 1] != 'Z') return 0;
    size_t body = length - 1;
    if (body < 19 || value[4] != '-' || value[7] != '-' ||
        value[10] != 'T' || value[13] != ':' || value[16] != ':') return 0;
    for (size_t i = 0; i < body; ++i) {
        if (i == 4 || i == 7 || i == 10 || i == 13 || i == 16) continue;
        if (i == 19 && body > 19 && value[i] == '.') continue;
        if (value[i] < '0' || value[i] > '9') return 0;
    }
    return body == 19 || (body >= 21 && value[19] == '.');
}

static int validate_v1_request(json_t *request, json_int_t *sequence) {
    static const char *fields[14] = {
        "contract", "version", "message_id", "kind", "installation_id",
        "project_id", "station_id", "driver_instance_id", "worker_id",
        "generation", "sequence", "sent_at", "correlation_id", "payload"
    };
    if (!json_is_object(request) || json_object_size(request) != 14u) return 0;
    for (size_t i = 0; i < 14u; ++i)
        if (!json_object_get(request, fields[i])) return 0;
    json_t *v = json_object_get(request, "contract");
    if (!json_is_string(v) || strcmp(json_string_value(v), "avic.driver.ipc") != 0) return 0;
    v = json_object_get(request, "version");
    if (!json_is_integer(v) || json_integer_value(v) != 1) return 0;
    v = json_object_get(request, "message_id");
    if (!json_is_string(v) || !uuid_ok(json_string_value(v))) return 0;
    v = json_object_get(request, "worker_id");
    if (!json_is_string(v) || !uuid_ok(json_string_value(v))) return 0;
    v = json_object_get(request, "kind");
    if (!json_is_string(v) || strlen(json_string_value(v)) == 0 ||
        strlen(json_string_value(v)) > 64) return 0;
    const char *scope_fields[] = {"installation_id", "project_id", "station_id", "driver_instance_id"};
    for (size_t i = 0; i < 4u; ++i) {
        v = json_object_get(request, scope_fields[i]);
        if (!json_is_string(v) || strlen(json_string_value(v)) == 0 ||
            strlen(json_string_value(v)) > 128) return 0;
    }
    v = json_object_get(request, "generation");
    if (!json_is_integer(v) || json_integer_value(v) <= 0) return 0;
    v = json_object_get(request, "sequence");
    if (!json_is_integer(v) || json_integer_value(v) <= 0) return 0;
    *sequence = json_integer_value(v);
    v = json_object_get(request, "sent_at");
    if (!json_is_string(v) || !valid_utc_timestamp(json_string_value(v))) return 0;
    if (!json_is_null(json_object_get(request, "correlation_id"))) return 0;
    return json_is_object(json_object_get(request, "payload"));
}
static int valid_stop_payload(json_t *payload, const char **attempt) {
    json_t *version = json_object_get(payload, "stop_version");
    json_t *id = json_object_get(payload, "lifecycle_attempt_id");
    if (!json_is_object(payload) || json_object_size(payload) != 2 ||
        !json_is_integer(version) || json_integer_value(version) != 1 ||
        !json_is_string(id) || !uuid_ok(json_string_value(id))) return 0;
    *attempt = json_string_value(id);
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
    char stamp[32];
    if(!utc_now(stamp)){json_decref(r);if(payload)json_decref(payload);return NULL;}
    json_object_set_new(r,"sent_at",json_string(stamp));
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
    if(!address_match(&read_target,src)||meta->invoke_id!=read_invoke_id)return;
    int n=rp_ack_decode_service_request(bytes,len,&d);
    if(n<0||d.application_data_len<=0||(unsigned)d.application_data_len>sizeof(read_data)){read_state=-1;return;}
    memcpy(read_data,d.application_data,(size_t)d.application_data_len);
    read_data_length=(unsigned)d.application_data_len;read_state=1;
}
static void error_handler(BACNET_ADDRESS *src,uint8_t invoke,BACNET_ERROR_CLASS c,BACNET_ERROR_CODE e) {
    if(address_match(&read_target,src)&&invoke==read_invoke_id){read_error_class=(unsigned)c;read_error_code=(unsigned)e;read_state=-2;}
}
static void abort_handler(BACNET_ADDRESS *src,uint8_t invoke,uint8_t reason,bool server) {
    (void)server;if(address_match(&read_target,src)&&invoke==read_invoke_id){read_abort_reason=reason;read_state=-3;}
}
static void reject_handler(BACNET_ADDRESS *src,uint8_t invoke,uint8_t reason) {
    if(address_match(&read_target,src)&&invoke==read_invoke_id){read_reject_reason=reason;read_state=-4;}
}
static int start_stack(worker_t *w) {
    char port[16]; snprintf(port,sizeof(port),"%u",w->local_port);
#ifdef _WIN32
    if(_putenv_s("BACNET_IP_PORT",port)!=0)return 0;
#else
    if(setenv("BACNET_IP_PORT",port,1)!=0)return 0;
#endif
    Device_Set_Object_Instance_Number(BACNET_MAX_INSTANCE); Device_Init(NULL); address_init();
    apdu_set_unconfirmed_handler(SERVICE_UNCONFIRMED_I_AM,handler_i_am_bind);
    apdu_set_confirmed_ack_handler(SERVICE_CONFIRMED_READ_PROPERTY,ack_handler);
    apdu_set_error_handler(SERVICE_CONFIRMED_READ_PROPERTY,error_handler);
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
    (void)w; datalink_cleanup(); read_invoke_id=0; read_state=0;
}
static json_t *do_read(worker_t *w,json_t *p,const char **kind) {
    json_int_t dev,obj,inst,prop,timeout;
    BACNET_ADDRESS target={0};
    const char *host=strval(p,"host");
    if(!host||strcmp(host,w->host)||!intval(p,"device_instance",&dev)||dev!=(json_int_t)w->device_instance||
       !intval(p,"object_type",&obj)||obj<0||obj>=MAX_BACNET_OBJECT_TYPE||
       !intval(p,"object_instance",&inst)||inst<0||inst>BACNET_MAX_INSTANCE||
       !intval(p,"property_id",&prop)||prop<0||prop>=MAX_BACNET_PROPERTY_ID||
       !intval(p,"timeout_ms",&timeout)||timeout<100||timeout>30000||(unsigned)timeout!=w->timeout_ms||
       !parse_ipv4(w->host,w->port,&target)){
        *kind="read_error";return error_payload("INVALID_READ","BACnet ReadProperty parameters are invalid or outside worker scope");
    }
    read_target=target; read_state=0; read_data_length=0; read_invoke_id=0;
    read_error_class=read_error_code=read_abort_reason=read_reject_reason=0;
    address_add(w->device_instance,MAX_APDU,&target);
    address_set_device_TTL(w->device_instance,0u,true);
    read_invoke_id=Send_Read_Property_Request(w->device_instance,(BACNET_OBJECT_TYPE)obj,
        (uint32_t)inst,(BACNET_PROPERTY_ID)prop,BACNET_ARRAY_ALL);
    if(!read_invoke_id){*kind="read_error";return error_payload("SEND_FAILED","BACnet stack could not allocate or send ReadProperty");}
    unsigned waits=(unsigned)((timeout+99)/100);
    unsigned maintenance_ms=0;
    for(unsigned i=0;i<waits&&read_state==0;i++){
        BACNET_ADDRESS source={0};uint8_t rx[MAX_MPDU]={0};
        uint16_t n=datalink_receive(&source,rx,MAX_MPDU,100u);
        if(n>0)npdu_handler(&source,rx,n);
        tsm_timer_milliseconds(100u);
        maintenance_ms += 100u;
        if (maintenance_ms >= 1000u) {
            datalink_maintenance_timer((uint16_t)(maintenance_ms / 1000u));
            maintenance_ms %= 1000u;
        }
        if(tsm_invoke_id_failed(read_invoke_id)&&read_state==0)read_state=-5;
    }
    if(read_state==1){
        json_t *decoded = avic_bacnet_decode_application_value(read_data, read_data_length);
        if (!decoded) {
            *kind = "read_error";
            if (read_invoke_id && !tsm_invoke_id_free(read_invoke_id)) tsm_free_invoke_id(read_invoke_id);
            read_invoke_id = 0;
            return error_payload("UNSUPPORTED_OR_MALFORMED_APPLICATION_DATA",
                "ReadProperty ACK did not contain exactly one supported BACnet application value");
        }
        json_t *v=json_pack("{s:i,s:i,s:i,s:i,s:i,s:o}",
            "device_instance",(int)w->device_instance,"object_type",(int)obj,
            "object_instance",(int)inst,"property_id",(int)prop,
            "application_data_length",(int)read_data_length,
            "typed_value",decoded);
        *kind="read_result";
        if (read_invoke_id && !tsm_invoke_id_free(read_invoke_id)) tsm_free_invoke_id(read_invoke_id);
        read_invoke_id=0;return v;
    }
    if(read_invoke_id&&!tsm_invoke_id_free(read_invoke_id))tsm_free_invoke_id(read_invoke_id);
    read_invoke_id=0;*kind="read_error";
    if(read_state==-2)return json_pack("{s:s,s:i,s:i}","code","BACNET_ERROR","error_class",(int)read_error_class,"error_code",(int)read_error_code);
    if(read_state==-3)return json_pack("{s:s,s:i}","code","BACNET_ABORT","abort_reason",(int)read_abort_reason);
    if(read_state==-4)return json_pack("{s:s,s:i}","code","BACNET_REJECT","reject_reason",(int)read_reject_reason);
    if(read_state==-5)return error_payload("BACNET_TSM_TIMEOUT","BACnet transaction timed out in TSM");
    return error_payload("BACNET_TIMEOUT_OR_MALFORMED_ACK","No valid ReadProperty ACK before deadline");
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
static int process(worker_t *w,json_t *r,int *exit_after) {
    const char *kind=strval(r,"kind"),*contract=strval(r,"contract");
    json_int_t version,seq;json_t *p=json_object_get(r,"payload");
    if(!kind||!contract||strcmp(contract,"avic.driver.ipc")||
       !validate_v1_request(r,&seq)||!json_is_object(p))return 0;
    if(!w->initialized){if(strcmp(kind,"initialize")||!same_scope(w,r))return 0;w->initialized=1;}
    else if(!scope_ok(w,r))return 0;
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
                "capabilities",json_pack("[s,s]","point.read","diagnostics.read"));}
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
            if(!proto||strcmp(proto,"bacnet-ip")||!host||strlen(host)>=sizeof(w->host)||
               !intval(p,"port",&port)||port<1||port>65535||
               !intval(p,"local_port",&local_port)||local_port<1||local_port>65535||
               !intval(p,"device_instance",&dev)||dev<0||dev>BACNET_MAX_INSTANCE||
               !intval(p,"timeout_ms",&to)||to<100||to>30000){
                out=error_payload("INVALID_CONFIGURATION","Expected bacnet-ip, IPv4 endpoint, remote port, local_port, device_instance and timeout_ms 100..30000");
            }else{BACNET_ADDRESS endpoint={0};
                if (!parse_ipv4(host,(unsigned)port,&endpoint)) {
                    out=error_payload("INVALID_CONFIGURATION","BACnet/IP host must be a valid IPv4 address");
                } else {
                    strcpy(w->host,host);w->port=(unsigned)port;w->local_port=(unsigned)local_port;w->device_instance=(unsigned)dev;w->timeout_ms=(unsigned)to;w->configured=1;
                    out_kind="configured";out=json_pack("{s:b,s:s}","configured",1,"protocol","bacnet-ip");
                }
            }
        }
    } else if(!strcmp(kind,"start")){
        if(!w->configured)out=error_payload("CONFIGURE_REQUIRED","Configure worker first");
        else if(!start_stack(w))out=error_payload("DATALINK_INIT_FAILED","BACnet/IP datalink initialization failed");
        else{w->started=1;out_kind="status";out=json_pack("{s:s,s:b}","state","RUNNING","write_supported",0);}
    } else if(!strcmp(kind,"read")){
        if(!w->started)out=error_payload("DRIVER_NOT_RUNNING","Worker is not running");
        else if(has_secret(p))out=error_payload("SECRET_IN_REQUEST","Secret field rejected");
        else out=do_read(w,p,&out_kind);
    } else if(!strcmp(kind,"stop")){
        const char *attempt = NULL;
        if (!valid_stop_payload(p, &attempt)) return 0;
        if(w->started)stop_stack(w);
        w->started=0;out_kind="stop_ack";
        out=json_pack("{s:i,s:s}","stop_version",1,"lifecycle_attempt_id",attempt);
        *exit_after=1;
    }
    else if(!strcmp(kind,"get_status")){out_kind="status";out=json_pack("{s:s,s:b,s:b}","state",w->started?"RUNNING":"STOPPED","configured",w->configured,"write_supported",0);}
    else if(!strcmp(kind,"shutdown")){out=error_payload("STOP_ACK_REQUIRED","Use correlated STOP v1; shutdown is not a supported lifecycle command");}
    else if(!strcmp(kind,"write")||!strcmp(kind,"write_point"))out=error_payload("WRITE_DISABLED","BACnet C Worker v1 is read-only");
    else out=error_payload("UNKNOWN_COMMAND","Unsupported IPC command");
    if (!out) return 0;
    json_t *reply = response(w, r, out_kind, out);
    if (!reply) return 0;
    int ok=write_frame(reply);json_decref(reply);return ok;
}
int main(int argc,char **argv) {
    (void)argv;if(argc!=1)return 64;
#ifdef _WIN32
    if(_setmode(_fileno(stdin),_O_BINARY)==-1||_setmode(_fileno(stdout),_O_BINARY)==-1)return 4;
#endif
    worker_t w;memset(&w,0,sizeof(w));
    for(;;){json_t *r=NULL;int rc=read_frame(&r);if(rc==0)break;if(rc<0){if(w.started)stop_stack(&w);return 2;}
        int quit=0;int ok=process(&w,r,&quit);json_decref(r);if(!ok){if(w.started)stop_stack(&w);return 3;}if(quit)break;}
    if (w.started) stop_stack(&w);
    return 0;
}
