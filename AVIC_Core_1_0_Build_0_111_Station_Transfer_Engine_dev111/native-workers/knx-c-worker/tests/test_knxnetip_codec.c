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

static void test_core_search_request_encode(void)
{
    const uint8_t multicast_ip[4] = {224,0,23,12};
    uint8_t packet[32] = {0};
    size_t written = 0;
    avic_knxnetip_view view;
    assert(avic_knx_search_request_encode(multicast_ip, 49152, packet, sizeof(packet), &written) == AVIC_KNX_OK);
    assert(written == 14u);
    assert(avic_knxnetip_decode(packet, written, &view) == AVIC_KNX_OK);
    assert(view.service_type == 0x0201u && view.body_length == 8u);
    assert(view.body[0] == 8u && view.body[1] == 1u);
    assert(view.body[2] == 224u && view.body[3] == 0u && view.body[4] == 23u && view.body[5] == 12u);
    assert(view.body[6] == 0xC0u && view.body[7] == 0x00u);
}

static void test_core_search_response_decode(void)
{
    uint8_t packet[6u + 8u + 54u + 4u] = {
        0x06,0x10,0x02,0x02,0x00,0x48,
        0x08,0x01,192,168,10,20,0x0e,0x57,
        0x36,0x01,0x02,0x00,0x11,0x01,0x00,0x2a,
        0x01,0x02,0x03,0x04,0x05,0x06,
        224,0,23,12,0xaa,0xbb,0xcc,0xdd,0xee,0xff,
        'A','V','I','C',' ','K','N','X',' ','G','a','t','e','w','a','y',
        0,0,0,0,0,0,0,0,0,0,0,0,0,0
    };
    avic_knx_search_response response;
    assert(avic_knx_search_response_decode(packet, sizeof(packet), &response) == AVIC_KNX_OK);
    assert(response.control_endpoint.address[0] == 192);
    assert(response.control_endpoint.address[3] == 20);
    assert(response.control_endpoint.port == 3671);
    assert(response.medium == 0x02);
    assert(response.individual_address == 0x1101);
    assert(response.project_installation_id == 42);
    assert(response.mac_address[0] == 0xaa && response.mac_address[5] == 0xff);
    assert(strcmp(response.friendly_name, "AVIC KNX Gateway") == 0);
    packet[14] = 0;
    assert(avic_knx_search_response_decode(packet, sizeof(packet), &response) == AVIC_KNX_LENGTH_MISMATCH);
}

static void test_tunneling_control_codec(void)
{
    const uint8_t local_ip[4] = {192, 168, 10, 100};
    uint8_t packet[64]; size_t written = 0;
    avic_knx_connect_response response;
    avic_knx_tunneling_view tunnel;
    avic_knx_tunneling_ack ack;
    assert(avic_knx_connect_request_encode(local_ip, 3671, packet, sizeof(packet), &written)==AVIC_KNX_OK);
    assert(written==18 && packet[2]==0x02 && packet[3]==0x05);
    assert(packet[6]==8 && packet[7]==1 && packet[8]==192 && packet[11]==100);
    assert(packet[12]==0x0e && packet[13]==0x57);
    assert(packet[14]==4 && packet[15]==4 && packet[16]==2 && packet[17]==0);

    {
        const uint8_t connect_response[] = {
            0x06,0x10,0x02,0x06,0x00,0x14,
            0x07,0x00,0x08,0x01,192,168,10,20,0x0e,0x57,0x04,0x04,0x02,0x00
        };
        assert(avic_knx_connect_response_decode(connect_response,sizeof(connect_response),&response)==AVIC_KNX_OK);
        assert(response.channel_id==7 && response.status==0);
        assert(response.data_endpoint.address[0]==192 && response.data_endpoint.address[3]==20);
        assert(response.data_endpoint.port==3671 && response.connection_type==4 && response.individual_address==0x0200);
    }
    {
        const uint8_t tunnel_request[] = {
            0x06,0x10,0x04,0x20,0x00,0x15,
            0x04,0x07,0x00,0x00,0x29,0x00,0xbc,0xe0,0x11,0x01,0x00,0x02,0x01,0x00,0x81
        };
        assert(avic_knx_tunneling_decode(tunnel_request,sizeof(tunnel_request),&tunnel)==AVIC_KNX_OK);
        assert(tunnel.channel_id==7 && tunnel.sequence==0 && tunnel.cemi_length==11);
        assert(avic_knx_tunneling_ack_encode(7,0,0,packet,sizeof(packet),&written)==AVIC_KNX_OK);
        assert(written==10 && packet[2]==0x04 && packet[3]==0x21);
        assert(packet[6]==4 && packet[7]==7 && packet[8]==0 && packet[9]==0);
        assert(avic_knx_tunneling_ack_decode(packet,written,&ack)==AVIC_KNX_OK);
        assert(ack.channel_id==7 && ack.sequence==0 && ack.status==0);
    }
    assert(avic_knx_connection_state_request_encode(local_ip,3671,7,packet,sizeof(packet),&written)==AVIC_KNX_OK);
    assert(written==16 && packet[2]==0x02 && packet[3]==0x07 && packet[6]==7 && packet[7]==0 && packet[8]==8);
    assert(avic_knx_disconnect_request_encode(local_ip,3671,7,packet,sizeof(packet),&written)==AVIC_KNX_OK);
    assert(written==16 && packet[2]==0x02 && packet[3]==0x09 && packet[6]==7 && packet[7]==0 && packet[8]==8);
}

static void test_group_read_write_cemi_builders(void)
{
    uint8_t cemi_bytes[64], tpdu[8], tunnel_packet[96];
    size_t cemi_length = 0, tpdu_length = 0, tunnel_length = 0;
    avic_knx_cemi_view cemi;
    avic_knx_tunneling_view tunnel;
    avic_knxnetip_view packet;
    assert(avic_knx_cemi_group_read_encode(0x1101,0x0002,cemi_bytes,sizeof(cemi_bytes),&cemi_length)==AVIC_KNX_OK);
    assert(avic_knx_cemi_decode(cemi_bytes,cemi_length,&cemi)==AVIC_KNX_OK);
    assert(cemi.message_code==0x11 && cemi.destination_is_group==1);
    assert(cemi.source_address==0x1101 && cemi.destination_address==0x0002);
    assert(cemi.tpdu_length==2 && cemi.tpdu[0]==0 && cemi.tpdu[1]==0);

    assert(avic_knx_dpt1_encode(1,tpdu,sizeof(tpdu),&tpdu_length)==AVIC_KNX_OK);
    assert(avic_knx_cemi_group_write_encode(0x1101,0x0002,tpdu,tpdu_length,
        cemi_bytes,sizeof(cemi_bytes),&cemi_length)==AVIC_KNX_OK);
    assert(avic_knx_cemi_decode(cemi_bytes,cemi_length,&cemi)==AVIC_KNX_OK);
    assert(cemi.tpdu_length==2 && cemi.tpdu[1]==0x81);

    assert(avic_knx_tunnel_request_encode(7,1,cemi_bytes,cemi_length,
        tunnel_packet,sizeof(tunnel_packet),&tunnel_length)==AVIC_KNX_OK);
    assert(avic_knxnetip_decode(tunnel_packet,tunnel_length,&packet)==AVIC_KNX_OK);
    assert(packet.service_type==0x0420);
    assert(avic_knx_tunneling_decode(tunnel_packet,tunnel_length,&tunnel)==AVIC_KNX_OK);
    assert(tunnel.channel_id==7 && tunnel.sequence==1 && tunnel.cemi_length==cemi_length);
    assert(memcmp(tunnel.cemi,cemi_bytes,cemi_length)==0);

    tpdu[1]=0x40;
    assert(avic_knx_cemi_group_write_encode(0x1101,0x0002,tpdu,tpdu_length,
        cemi_bytes,sizeof(cemi_bytes),&cemi_length)==AVIC_KNX_BAD_TPDU);
}

static void test_cemi_group_address(void)
{
    const uint8_t cemi[] = {
        0x29,0x00,0xBC,0xE0,0x11,0x01,0x00,0x02,0x01,0x00,0x81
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
    {
        float percentage = 0.0f;
        assert(avic_knx_dpt5_001_encode(50.0f,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK);
        assert(avic_knx_dpt5_001_decode(tpdu,n,&percentage)==AVIC_KNX_OK);
        assert(fabsf(percentage-50.0f)<0.3f);
        assert(avic_knx_dpt5_001_encode(101.0f,tpdu,sizeof(tpdu),&n)==AVIC_KNX_VALUE_OUT_OF_RANGE);
    }
    assert(avic_knx_dpt5_decode(tpdu,2,&value)==AVIC_KNX_BAD_TPDU);
}

static void test_dpt9_and_dpt14(void)
{
    uint8_t tpdu[8]; size_t n = 0; float value = 0.0f;
    assert(avic_knx_dpt9_encode(21.5f,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK && n==4);
    assert(avic_knx_dpt9_decode(tpdu,n,&value)==AVIC_KNX_OK);
    assert(fabsf(value-21.5f)<0.02f);
    assert(avic_knx_dpt9_encode(-21.5f,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK);
    assert(avic_knx_dpt9_decode(tpdu,n,&value)==AVIC_KNX_OK);
    assert(fabsf(value+21.5f)<0.02f);
    assert(avic_knx_dpt14_encode(123.25f,tpdu,sizeof(tpdu),&n)==AVIC_KNX_OK && n==6);
    assert(avic_knx_dpt14_decode(tpdu,n,&value)==AVIC_KNX_OK);
    assert(fabsf(value-123.25f)<0.0001f);
    assert(avic_knx_dpt14_encode(NAN,tpdu,sizeof(tpdu),&n)==AVIC_KNX_VALUE_OUT_OF_RANGE);
}

int main(void)
{
    test_knxnetip_header();
    test_core_search_request_encode();
    test_core_search_response_decode();
    test_tunneling_control_codec();
    test_group_read_write_cemi_builders();
    test_cemi_group_address();
    test_dpt1_and_dpt5();
    test_dpt9_and_dpt14();
    puts("KNXnet/IP codec tests passed");
    return 0;
}
