#include "bacnet_read_transaction_v1.h"
#include <string.h>
void avic_bacnet_read_transaction_init(avic_bacnet_read_transaction *tx){if(tx)memset(tx,0,sizeof(*tx));}
int avic_bacnet_read_transaction_begin(avic_bacnet_read_transaction *tx,uint8_t id,uint32_t ot,uint32_t oi,uint32_t p,uint32_t ai){
 if(!tx||!id)return 0; avic_bacnet_read_transaction_init(tx);tx->invoke_id=id;
 tx->expected_object_type=ot;tx->expected_object_instance=oi;tx->expected_property_id=p;tx->expected_array_index=ai;tx->state=AVIC_BACNET_READ_PENDING;return 1;
}
int avic_bacnet_read_transaction_matches(const avic_bacnet_read_transaction *tx,uint8_t id){return tx&&tx->invoke_id&&tx->invoke_id==id&&tx->state==AVIC_BACNET_READ_PENDING;}
int avic_bacnet_read_transaction_ack(avic_bacnet_read_transaction *tx,uint8_t id,uint32_t ot,uint32_t oi,uint32_t p,uint32_t ai,const uint8_t *data,size_t n){
 if(!avic_bacnet_read_transaction_matches(tx,id))return 0;
 if(ot!=tx->expected_object_type||oi!=tx->expected_object_instance||p!=tx->expected_property_id||ai!=tx->expected_array_index||!data||!n||n>sizeof(tx->data)){tx->state=AVIC_BACNET_READ_MALFORMED_ACK;return 1;}
 memcpy(tx->data,data,n);tx->data_length=n;tx->state=AVIC_BACNET_READ_SUCCESS;return 1;
}
int avic_bacnet_read_transaction_error(avic_bacnet_read_transaction *tx,uint8_t id,unsigned c,unsigned e){if(!avic_bacnet_read_transaction_matches(tx,id))return 0;tx->error_class=c;tx->error_code=e;tx->state=AVIC_BACNET_READ_ERROR;return 1;}
int avic_bacnet_read_transaction_abort(avic_bacnet_read_transaction *tx,uint8_t id,unsigned r){if(!avic_bacnet_read_transaction_matches(tx,id))return 0;tx->abort_reason=r;tx->state=AVIC_BACNET_READ_ABORT;return 1;}
int avic_bacnet_read_transaction_reject(avic_bacnet_read_transaction *tx,uint8_t id,unsigned r){if(!avic_bacnet_read_transaction_matches(tx,id))return 0;tx->reject_reason=r;tx->state=AVIC_BACNET_READ_REJECT;return 1;}
int avic_bacnet_read_transaction_fail(avic_bacnet_read_transaction *tx,avic_bacnet_read_state s){
 if(!tx||tx->state!=AVIC_BACNET_READ_PENDING||(s!=AVIC_BACNET_READ_TSM_TIMEOUT&&s!=AVIC_BACNET_READ_CLOCK_FAILURE))return 0;tx->state=s;return 1;
}
