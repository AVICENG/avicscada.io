#include "bacnet_object_type_metadata.h"
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "CHECK failed at %s:%d: %s\\n", __FILE__, __LINE__, #condition); \
        return 1; \
    } \
} while (0)

static int contains(const avic_bacnet_object_type_metadata *m, uint32_t id)
{
    if (!m) return 0;
    for (size_t i = 0; i < m->required_property_count; ++i) {
        if (m->required_property_ids[i] == id) return 1;
    }
    return 0;
}

int main(void)
{
    CHECK(sizeof(avic_bacnet_object_type_catalog) /
          sizeof(avic_bacnet_object_type_catalog[0]) == 43u);

    const avic_bacnet_object_type_metadata *ai =
        avic_bacnet_object_type_metadata_find(0u);
    CHECK(ai != NULL);
    CHECK(strcmp(ai->name, "AnalogInput") == 0);
    CHECK(contains(ai, 75u) && contains(ai, 77u) && contains(ai, 85u));
    CHECK(contains(ai, 111u) && contains(ai, 117u) && !contains(ai, 28u));

    const avic_bacnet_object_type_metadata *ao =
        avic_bacnet_object_type_metadata_find(1u);
    CHECK(ao != NULL && contains(ao, 87u) && contains(ao, 104u));

    /* PropertyInfo.isArray()/getSize() parity from Niagara objectTypes.xml. */
    const avic_bacnet_property_metadata *av_priority =
        avic_bacnet_property_metadata_find(2u, 87u);
    CHECK(av_priority != NULL && av_priority->asn_type == -2);
    CHECK(av_priority->array_size == 16);
    const avic_bacnet_property_metadata *msv_state_text =
        avic_bacnet_property_metadata_find(19u, 110u);
    CHECK(msv_state_text != NULL && msv_state_text->asn_type == -2);
    CHECK(msv_state_text->array_size == -1);

    const avic_bacnet_object_type_metadata *device =
        avic_bacnet_object_type_metadata_find(8u);
    CHECK(device != NULL && contains(device, 97u) && contains(device, 76u));

    CHECK(avic_bacnet_object_type_metadata_find(999u) == NULL);
    puts("BACnet Niagara required-property metadata: PASS");
    return 0;
}
