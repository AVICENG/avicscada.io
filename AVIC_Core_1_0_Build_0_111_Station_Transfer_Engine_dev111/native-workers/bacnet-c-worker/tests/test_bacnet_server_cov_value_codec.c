#include "bacnet_server_cov_value_codec.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static json_t *parse(const char *text)
{
    json_error_t error;
    json_t *value = json_loads(text, 0, &error);
    assert(value != NULL);
    return value;
}

static void test_rust_serde_enum_variants(void)
{
    BACNET_APPLICATION_DATA_VALUE value;
    json_t *source;

    source = parse("{\"Null\":null}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 1);
    assert(value.tag == BACNET_APPLICATION_TAG_NULL);
    json_decref(source);

    source = parse("{\"Real\":21.75}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 1);
    assert(value.tag == BACNET_APPLICATION_TAG_REAL);
    assert(value.type.Real > 21.74f && value.type.Real < 21.76f);
    json_decref(source);

    source = parse("{\"Boolean\":true}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 1);
    assert(value.tag == BACNET_APPLICATION_TAG_BOOLEAN);
    assert(value.type.Boolean == true);
    json_decref(source);

    source = parse("{\"Unsigned\":4294967295}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 1);
    assert(value.tag == BACNET_APPLICATION_TAG_UNSIGNED_INT);
    assert(value.type.Unsigned_Int == UINT32_MAX);
    json_decref(source);

    source = parse("{\"Signed\":-2147483648}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 1);
    assert(value.tag == BACNET_APPLICATION_TAG_SIGNED_INT);
    assert(value.type.Signed_Int == INT32_MIN);
    json_decref(source);

    source = parse("{\"Text\":\"AVIC COV\"}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 1);
    assert(value.tag == BACNET_APPLICATION_TAG_CHARACTER_STRING);
    json_decref(source);
}

static void test_reject_invalid_or_ambiguous_values(void)
{
    BACNET_APPLICATION_DATA_VALUE value;
    json_t *source;

    source = parse("{\"Real\":\"21.75\"}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 0);
    json_decref(source);

    source = parse("{\"Unsigned\":-1}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 0);
    json_decref(source);

    source = parse("{\"Signed\":2147483648}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 0);
    json_decref(source);

    source = parse("{\"Text\":42}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 0);
    json_decref(source);

    source = parse("{\"Null\":null,\"Real\":1.0}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 0);
    json_decref(source);

    source = parse("{\"Unknown\":1}");
    assert(avic_bacnet_cov_decode_value(source, &value) == 0);
    json_decref(source);

    source = parse("null");
    assert(avic_bacnet_cov_decode_value(source, &value) == 0);
    json_decref(source);
}

int main(void)
{
    test_rust_serde_enum_variants();
    test_reject_invalid_or_ambiguous_values();
    puts("BACnet COV Rust serde value codec tests passed");
    return 0;
}
