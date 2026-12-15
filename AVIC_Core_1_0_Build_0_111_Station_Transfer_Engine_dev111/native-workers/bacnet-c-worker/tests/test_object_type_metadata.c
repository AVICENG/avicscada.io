#include "bacnet_object_type_metadata.h"
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
static int contains(const avic_bacnet_object_type_metadata *m, uint32_t id)
{
    if (!m) return 0;
    for (size_t i=0;i<m->required_property_count;i++)
        if (m->required_property_ids[i]==id) return 1;
    return 0;
}
int main(void)
{
    assert(sizeof(avic_bacnet_object_type_catalog)/sizeof(avic_bacnet_object_type_catalog[0])==43u);
    const avic_bacnet_object_type_metadata *ai=avic_bacnet_object_type_metadata_find(0u);
    assert(ai && strcmp(ai->name,"AnalogInput")==0);
    assert(contains(ai,75u) && contains(ai,77u) && contains(ai,85u));
    assert(contains(ai,111u) && contains(ai,117u) && !contains(ai,28u));
    const avic_bacnet_object_type_metadata *ao=avic_bacnet_object_type_metadata_find(1u);
    assert(ao && contains(ao,87u) && contains(ao,104u));
    const avic_bacnet_object_type_metadata *device=avic_bacnet_object_type_metadata_find(8u);
    assert(device && contains(device,97u) && contains(device,76u));
    assert(avic_bacnet_object_type_metadata_find(999u)==NULL);
    puts("BACnet Niagara required-property metadata: PASS");
    return 0;
}
