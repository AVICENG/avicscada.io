#include "knxnetip_codec.h"

#include <assert.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static void test_knxnetip_header(void)
{
    const uint8_t packet[] = {0x06,0x10,0x04,0x20,0x00,0x06};
    uint8_t out[16]; size_t written = 0; avic_knxnetip_view view;
    assert(avic_knxnetip_decode(packet,sizeof(packet),&view)==AVIC_KNX_OK);
    assert(view.service_type==0x0420 && view.body_length==0);
    assert(avic_knxnetip_encode(0x0420,NULL,0,out,sizeof(out),&written)==AVIC_KNX_OK);
    assert(written==sizeof(packet) && memcmp(out,packet,sizeof(packet))==0);
    assert(avic_knxnetip_decode(packet,5,&view)==AVIC_KNX_TRUNCATED);
    { uint8_t bad[6]; memcpy(bad,packet,6); bad[0]=5;
      assert(avic_knxnetip_decode(bad,6,&view)==AVIC_KNX_BAD_HEADER_LENGTH); }
    { uint8_t bad[6]; memcpy(bad,packet,6); bad[1]=0x11;
      assert(avic_knxnetip_decode(bad,6,&view)==AVIC_KNX_BAD_VERSION); }
    { uint8_t bad[6]; memcpy(bad,packet,6); bad[5]=7;
      assert(avic_knxnetip_decode(bad,6,&view)==AVIC_KNX_LENGTH_MISMATCH); }
    { uint8_t bad[6]; memcpy(bad,packet,6); bad[2]=0x7f;
      assert(avic_knxnetip_decode(bad,6,&view)==AVIC_KNX_UNSUPPORTED_SERVICE); }
}

static void test_cemi_group_address(void)
{
    const uint8_t cemi[] = {
        0x29,0x00,0xBC,0xE0,0x11,0x01,0x00,0x02,0x00,0x81
    };
    avic_knx_cemi_view view; avic_knx_group_address group;
    assert(avic_knx_cemi_decode(cemi,sizeof(cemi),&view)==AVIC_KNX_OK);
    assert(view.message_code==0x29 && view.destination_is_group==1);
    assert(view.source_address==0x1101 && view.destination_address==0x0002);
    assert(view.tpdu_length==2);
    assert(avic_knx_group_address_parse(view.destination_address,&group)==AVIC_KNX_OK);
    assert(group.main==0 && group.middle==0 && group.sub==2);
    assert(avic_knx_group_address_pack(1,2,3)==0x0A03);
    { uint8_t bad[sizeof(cemi)]; memcpy(bad,cemi,sizeof(cemi)); bad[1]=0xff;
      assert(avic_knx_cemi_decode(bad,sizeof(bad),&view)==AVIC_KNX_BAD_CEMI_LENGTH); }
    { uint8_t bad[sizeof(cemi)]; memcpy(bad,cemi,sizeof(cemi)); bad[0]=0x55;
      assert(avic_knx_cemi_decode(bad,sizeof(bad),&view)==AVIC_KNX_BAD_CEMI_MESSAGE); }
}

static void test_dpt1_and_dpt5(void)
{
    uint8_t tpdu[8], value = 0; size_t n = 0;
    assert(avic_knx_dpt1_encode(1,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK && n==2);
    assert(avic_knx_dpt1_decode(tpdu,n,&value)==AVIC_KNX_OK && value==1);
    assert(avic_knx_dpt1_encode(2,tpdu,sizeof(tpdu),&n)==AVIC_KNX_VALUE_OUT_OF_RANGE);
    assert(avic_knx_dpt5_encode(231,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK && n==3);
    assert(avic_knx_dpt5_decode(tpdu,n,&value)==AVIC_KNX_OK && value==231);
    assert(avic_knx_dpt5_decode(tpdu,2,&value)==AVIC_KNX_BAD_TPDU);
}

static void test_dpt9_and_dpt14(void)
{
    uint8_t tpdu[8]; size_t n = 0; float value = 0.0f;
    assert(avic_knx_dpt9_encode(21.5f,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK && n==4);
    assert(avic_knx_dpt9_decode(tpdu,n,&value)==AVIC_KNX_OK);
    assert(fabsf(value-21.5f)<0.02f);
    assert(avic_knx_dpt14_encode(123.25f,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK && n==6);
    assert(avic_knx_dpt14_decode(tpdu,n,&value)==AVIC_KNX_OK);
    assert(fabsf(value-123.25f)<0.0001f);
    assert(avic_knx_dpt14_encode(NAN,tpdu,sizeof(tpdu),&n)==AVIC_KNX_VALUE_OUT_OF_RANGE);
}

int main(void)
{
    test_knxnetip_header();
    test_cemi_group_address();
    test_dpt1_and_dpt5();
    test_dpt9_and_dpt14();
    puts("KNXnet/IP codec tests passed");
    return 0;
}
