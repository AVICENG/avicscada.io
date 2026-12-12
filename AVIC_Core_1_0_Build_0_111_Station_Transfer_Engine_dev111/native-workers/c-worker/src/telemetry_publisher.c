#include "telemetry_publisher.h"
#include "avic_worker_data_v1.h"
#include "avic_worker_uds_client.h"
#include <limits.h>
#include <stdlib.h>
#include <string.h>

#define MAX_BINDINGS 4096u
#ifdef _WIN32
#define MAX_ENDPOINT 240u
#else
#define MAX_ENDPOINT 100u
#endif
#define MAX_POINT_ID 128u
typedef struct { uint32_t unit_id,function,address; char point_id[MAX_POINT_ID+1u]; } binding_t;
struct avic_modbus_telemetry_publisher {
 avic_worker_uds_config transport; char endpoint[MAX_ENDPOINT+1u];
#ifdef _WIN32
 char sid[184];
#else
 uid_t uid; gid_t gid;
#endif
 char worker_id[AVIC_WORKER_ID_CAPACITY]; uint64_t generation,next_sequence;
 binding_t *bindings; size_t count;
};
static int u32(json_t *o,const char *k,uint32_t *v) {
 json_t *x=json_object_get(o,k); if(!json_is_integer(x)) return 0;
 json_int_t n=json_integer_value(x); if(n<0||(uint64_t)n>UINT32_MAX) return 0;
 *v=(uint32_t)n; return 1;
}
static int configured_unit_id(json_t *config, uint32_t unit_id) {
 json_t *items=json_object_get(config,"unit_ids");
 if(!items) {
  uint32_t configured=0;
  return u32(config,"unit_id",&configured)&&configured==unit_id;
 }
 if(!json_is_array(items)||json_array_size(items)==0||json_array_size(items)>247)return 0;
 for(size_t i=0;i<json_array_size(items);i++) {
  json_t *item=json_array_get(items,i);
  if(!json_is_integer(item))return 0;
  json_int_t value=json_integer_value(item);
  if(value<1||value>247)return 0;
  if((uint32_t)value==unit_id)return 1;
 }
 return 0;
}
static int text_ok(const char *s,size_t max) {
 if(!s||!*s||strlen(s)>max) return 0;
 for(const unsigned char *p=(const unsigned char*)s;*p;p++) if(*p<0x20||*p==0x7f) return 0;
 return 1;
}
static int exact_keys(json_t *o,const char *const *keys,size_t n) {
 if(!json_is_object(o)) return 0;
 const char *k;
 json_t *v;
 json_object_foreach(o,k,v) { (void)v; int found=0;
  for(size_t i=0;i<n;i++) if(strcmp(k,keys[i])==0){found=1;break;}
  if(!found)return 0;
 } return 1;
}
int avic_modbus_telemetry_publisher_configure(
 avic_modbus_telemetry_publisher **out,json_t *config,const char *worker_id,uint64_t generation) {
 static const char *const tcp_root_keys[]={
  "protocol","host","port","unit_id","unit_ids","timeout","data_plane","point_bindings"
 };
 static const char *const rtu_root_keys[]={
  "protocol","serial_port","baud_rate","unit_id","timeout","parity",
  "data_bits","stop_bits","rts_mode","unit_ids","data_plane","point_bindings"
 };
 static const char *const dp_keys[]={"endpoint","expected_server_pid","connect_timeout_ms","io_timeout_ms","worker_id","generation","runtime_generation","epoch","session_id",
#ifdef _WIN32
 "expected_server_sid"
#else
 "expected_server_uid","expected_server_gid"
#endif
 };
 if(!out||!json_is_object(config)||!text_ok(worker_id,36)||generation==0)return -1;
 *out=NULL;
 const char *protocol=json_string_value(json_object_get(config,"protocol"));
 const char *const *root_keys=NULL;
 size_t root_key_count=0;
 if(protocol&&strcmp(protocol,"modbus-tcp")==0){
  root_keys=tcp_root_keys;root_key_count=sizeof(tcp_root_keys)/sizeof(tcp_root_keys[0]);
 }else if(protocol&&strcmp(protocol,"modbus-rtu")==0){
  root_keys=rtu_root_keys;root_key_count=sizeof(rtu_root_keys)/sizeof(rtu_root_keys[0]);
 }else return -1;
 if(!json_object_get(config,"data_plane")&&!json_object_get(config,"point_bindings"))return 0;
 if(!exact_keys(config,root_keys,root_key_count))return -1;
 json_t *dp=json_object_get(config,"data_plane"),*items=json_object_get(config,"point_bindings");
 if(!exact_keys(dp,dp_keys,sizeof(dp_keys)/sizeof(dp_keys[0]))||!json_is_array(items)
    ||json_array_size(items)==0||json_array_size(items)>MAX_BINDINGS)return -1;
 const char *endpoint=json_string_value(json_object_get(dp,"endpoint"));
 const char *did=json_string_value(json_object_get(dp,"worker_id"));
 uint32_t pid,ct,io; json_t *gen=json_object_get(dp,"generation");
 json_t *runtime_gen=json_object_get(dp,"runtime_generation"),*epoch=json_object_get(dp,"epoch");
 const char *session_id=json_string_value(json_object_get(dp,"session_id"));
 if(!text_ok(endpoint,MAX_ENDPOINT)||!text_ok(did,36)||strcmp(did,worker_id)!=0
    ||!u32(dp,"expected_server_pid",&pid)||pid==0||!u32(dp,"connect_timeout_ms",&ct)||ct==0||ct>60000
    ||!u32(dp,"io_timeout_ms",&io)||io==0||io>60000||!json_is_integer(gen)
    ||json_integer_value(gen)<=0||(uint64_t)json_integer_value(gen)!=generation
    ||!json_is_integer(runtime_gen)||json_integer_value(runtime_gen)<=0
    ||!json_is_integer(epoch)||json_integer_value(epoch)<=0
    ||json_integer_value(runtime_gen)!=json_integer_value(epoch)||!text_ok(session_id,128))return -1;
#ifndef _WIN32
 if(pid>(uint32_t)INT_MAX)return -1;
 uint32_t uid,gid; if(!u32(dp,"expected_server_uid",&uid)||!u32(dp,"expected_server_gid",&gid))return -1;
#endif
 avic_modbus_telemetry_publisher *p=calloc(1,sizeof(*p)); if(!p)return -1;
 p->bindings=calloc(json_array_size(items),sizeof(binding_t)); if(!p->bindings){free(p);return -1;}
 memcpy(p->endpoint,endpoint,strlen(endpoint)+1); memcpy(p->worker_id,worker_id,strlen(worker_id)+1);
 p->generation=generation;p->next_sequence=1;p->transport.socket_path=p->endpoint;
 p->transport.expected_server_pid=(avic_worker_pid_t)pid;p->transport.connect_timeout_ms=ct;p->transport.io_timeout_ms=io;
#ifdef _WIN32
 const char *sid=json_string_value(json_object_get(dp,"expected_server_sid"));
 if(!text_ok(sid,183)){avic_modbus_telemetry_publisher_destroy(p);return -1;}
 memcpy(p->sid,sid,strlen(sid)+1);p->transport.expected_server_sid=p->sid;
#else
 p->uid=(uid_t)uid;p->gid=(gid_t)gid;
 if((uint32_t)p->uid!=uid||(uint32_t)p->gid!=gid){avic_modbus_telemetry_publisher_destroy(p);return -1;}
 p->transport.expected_server_uid=p->uid;p->transport.expected_server_gid=p->gid;
#endif
 for(size_t i=0;i<json_array_size(items);i++){
  json_t *b=json_array_get(items,i);const char *id=json_string_value(json_object_get(b,"point_id"));
  if(!exact_keys(b,(const char*const[]){"unit_id","function","address","point_id"},4)
     ||!u32(b,"unit_id",&p->bindings[i].unit_id)||p->bindings[i].unit_id<1||p->bindings[i].unit_id>247
     ||!u32(b,"function",&p->bindings[i].function)||p->bindings[i].function<1||p->bindings[i].function>4
     ||!u32(b,"address",&p->bindings[i].address)||p->bindings[i].address>65535
     ||!configured_unit_id(config,p->bindings[i].unit_id)
     ||!text_ok(id,MAX_POINT_ID)){avic_modbus_telemetry_publisher_destroy(p);return -1;}
  memcpy(p->bindings[i].point_id,id,strlen(id)+1);
  for(size_t j=0;j<i;j++)if((p->bindings[j].unit_id==p->bindings[i].unit_id
    &&p->bindings[j].function==p->bindings[i].function&&p->bindings[j].address==p->bindings[i].address)
    ||strcmp(p->bindings[j].point_id,id)==0){avic_modbus_telemetry_publisher_destroy(p);return -1;}
 }
 p->count=json_array_size(items);*out=p;return 1;
}
int avic_modbus_telemetry_publish_batch(
 avic_modbus_telemetry_publisher *p,uint32_t unit,uint32_t function,
 uint32_t start_address,const json_t *values) {
 if(!p) return 2;
 if(!json_is_array(values)||function<1||function>4||unit<1||unit>247) return -1;
 size_t count=json_array_size(values);
 if(count==0||count>MAX_BINDINGS||start_address>UINT32_MAX-(uint32_t)(count-1)) return -1;
 json_t *items=json_array();
 json_t *batch=json_object();
 if(!items||!batch) goto fail;
 size_t mapped=0;
 for(size_t i=0;i<count;i++) {
  const json_t *value=json_array_get(values,i);
  if(function<=2) {
   if(!json_is_boolean(value)) goto fail;
  } else {
   if(!json_is_integer(value)) goto fail;
   json_int_t number=json_integer_value(value);
   if(number<0||number>UINT16_MAX) goto fail;
  }
  uint32_t address=start_address+(uint32_t)i;
  const binding_t *binding=NULL;
  for(size_t j=0;j<p->count;j++) {
   if(p->bindings[j].unit_id==unit&&p->bindings[j].function==function
      &&p->bindings[j].address==address) {
    binding=&p->bindings[j];
    break;
   }
  }
  if(!binding) continue;
  json_t *item=json_object();
  if(!item) goto fail;
  if(json_object_set_new(item,"point_id",json_string(binding->point_id))!=0
     ||json_object_set(item,"value",(json_t *)value)!=0
     ||json_object_set_new(item,"quality",json_string("GOOD"))!=0
     ||json_object_set_new(item,"sequence",json_integer(1))!=0
     ||json_object_set_new(item,"source_timestamp_ns",json_null())!=0
     ||json_object_set_new(item,"status_flags",json_integer(0))!=0) {
   json_decref(item);
   goto fail;
  }
  if(json_array_append_new(items,item)!=0) goto fail;
  mapped++;
 }
 if(mapped==0) {
  json_decref(items);
  json_decref(batch);
  return 0;
 }
 if(p->next_sequence==0||p->next_sequence>(uint64_t)INT64_MAX) goto fail;
 uint64_t sequence=p->next_sequence++;
 for(size_t i=0;i<mapped;i++) {
  json_t *item=json_array_get(items,i);
  if(json_object_set_new(item,"sequence",json_integer((json_int_t)sequence))!=0)
   goto fail;
 }
 if(json_object_set_new(batch,"schema_version",json_integer(1))!=0) goto fail;
 int items_status=json_object_set_new(batch,"items",items);
 items=NULL; /* json_object_set_new consumes the reference on success or failure. */
 if(items_status!=0) goto fail;
 char *payload=json_dumps(batch,JSON_COMPACT|JSON_ENSURE_ASCII);
 if(!payload) goto fail;
 size_t payload_length=strlen(payload);
 if(payload_length==0||payload_length>AVIC_WORKER_MAX_PAYLOAD_BYTES) {
  free(payload);
  goto fail;
 }
 size_t frame_length=AVIC_WORKER_HEADER_SIZE+payload_length,written=0;
 uint8_t *frame=malloc(frame_length);
 if(!frame) {
  free(payload);
  goto fail;
 }
 avic_worker_frame_fields fields;
 memset(&fields,0,sizeof(fields));
 fields.message_kind=AVIC_WORKER_TELEMETRY_BATCH;
 fields.worker_id=p->worker_id;
 fields.station_generation=p->generation;
 fields.sequence=sequence;
 fields.correlation_id=sequence;
 int encoded=avic_worker_frame_encode(frame,frame_length,&fields,
  (const uint8_t *)payload,payload_length,&written)==AVIC_WORKER_FRAME_OK
  &&written==frame_length;
 free(payload);
 if(!encoded) {
  free(frame);
  goto fail;
 }
 const avic_worker_retry_policy retry={3,25,100,500};
 uint16_t nack=0;
 avic_worker_uds_status status=avic_worker_uds_send_telemetry_with_retry(
  &p->transport,frame,frame_length,&retry,&nack);
 free(frame);
 json_decref(batch);
 return status==AVIC_WORKER_UDS_OK?1:-1;
fail:
 if(items) json_decref(items);
 if(batch) json_decref(batch);
 return -1;
}

int avic_modbus_telemetry_publish_read(
 avic_modbus_telemetry_publisher *p,uint32_t unit,uint32_t function,
 uint32_t address,const json_t *value) {
 if(!value) return -1;
 json_t *values=json_array();
 if(!values) return -1;
 if(json_array_append(values,(json_t *)value)!=0) {
  json_decref(values);
  return -1;
 }
 int result=avic_modbus_telemetry_publish_batch(p,unit,function,address,values);
 json_decref(values);
 return result;
}

void avic_modbus_telemetry_publisher_destroy(avic_modbus_telemetry_publisher *p){if(p){free(p->bindings);free(p);}}
