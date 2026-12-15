/* Generated from Tridium bacnet-rt.jar: com/tridium/bacnet/objectTypes.xml.
 * Semantics: ObjectTypeList.getRequiredProperties() selects XML r="true".
 * Niagara Java is a behavioral reference; no Java code is copied.
 */
#ifndef AVIC_BACNET_OBJECT_TYPE_METADATA_H
#define AVIC_BACNET_OBJECT_TYPE_METADATA_H
#include <stddef.h>
#include <stdint.h>
typedef struct {
    uint32_t object_type;
    const char *name;
    const uint32_t *required_property_ids;
    size_t required_property_count;
} avic_bacnet_object_type_metadata;
static const uint32_t avic_bacnet_required_analoginput[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 117u, 371u};
static const uint32_t avic_bacnet_required_analogoutput[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 117u, 87u, 104u, 371u};
static const uint32_t avic_bacnet_required_analogvalue[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 117u, 371u};
static const uint32_t avic_bacnet_required_binaryinput[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 84u, 371u};
static const uint32_t avic_bacnet_required_binaryoutput[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 84u, 87u, 104u, 371u};
static const uint32_t avic_bacnet_required_binaryvalue[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 371u};
static const uint32_t avic_bacnet_required_calendar[] = {75u, 77u, 79u, 85u, 23u, 371u};
static const uint32_t avic_bacnet_required_command[] = {75u, 77u, 79u, 85u, 47u, 9u, 2u, 371u};
static const uint32_t avic_bacnet_required_device[] = {75u, 77u, 79u, 112u, 121u, 120u, 70u, 44u, 12u, 98u, 139u, 97u, 96u, 76u, 62u, 107u, 11u, 73u, 30u, 155u, 371u};
static const uint32_t avic_bacnet_required_eventenrollment[] = {75u, 77u, 79u, 37u, 72u, 83u, 78u, 36u, 35u, 0u, 17u, 130u, 353u, 103u, 111u, 130u, 371u};
static const uint32_t avic_bacnet_required_file[] = {75u, 77u, 79u, 43u, 42u, 71u, 13u, 99u, 41u, 371u};
static const uint32_t avic_bacnet_required_group[] = {75u, 77u, 79u, 53u, 85u, 371u};
static const uint32_t avic_bacnet_required_loop[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 82u, 60u, 19u, 21u, 20u, 109u, 108u, 2u, 88u, 371u};
static const uint32_t avic_bacnet_required_multistateinput[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 74u, 371u};
static const uint32_t avic_bacnet_required_multistateoutput[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 74u, 87u, 104u, 371u};
static const uint32_t avic_bacnet_required_notificationclass[] = {75u, 77u, 79u, 17u, 86u, 1u, 102u, 371u};
static const uint32_t avic_bacnet_required_program[] = {75u, 77u, 79u, 92u, 90u, 111u, 81u, 371u};
static const uint32_t avic_bacnet_required_schedule[] = {75u, 77u, 79u, 85u, 32u, 174u, 54u, 88u, 111u, 103u, 81u, 371u};
static const uint32_t avic_bacnet_required_averaging[] = {75u, 77u, 79u, 136u, 125u, 135u, 146u, 78u, 371u};
static const uint32_t avic_bacnet_required_multistatevalue[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 74u, 371u};
static const uint32_t avic_bacnet_required_trendlog[] = {75u, 77u, 79u, 133u, 144u, 126u, 141u, 145u, 36u, 197u, 111u, 371u};
static const uint32_t avic_bacnet_required_lifesafetypoint[] = {75u, 77u, 79u, 85u, 164u, 111u, 36u, 103u, 81u, 160u, 175u, 163u, 161u, 371u};
static const uint32_t avic_bacnet_required_lifesafetyzone[] = {75u, 77u, 79u, 85u, 164u, 111u, 36u, 103u, 81u, 160u, 175u, 163u, 161u, 165u, 371u};
static const uint32_t avic_bacnet_required_accumulator[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 187u, 117u, 65u, 371u};
static const uint32_t avic_bacnet_required_pulseconverter[] = {75u, 77u, 79u, 85u, 111u, 36u, 81u, 117u, 188u, 176u, 177u, 189u, 179u, 178u, 371u};
static const uint32_t avic_bacnet_required_eventlog[] = {75u, 77u, 79u, 111u, 36u, 133u, 144u, 126u, 141u, 145u, 371u};
static const uint32_t avic_bacnet_required_trendlogmultiple[] = {75u, 77u, 79u, 111u, 36u, 133u, 132u, 197u, 134u, 144u, 126u, 141u, 145u, 371u};
static const uint32_t avic_bacnet_required_loadcontrol[] = {75u, 77u, 79u, 85u, 111u, 36u, 218u, 142u, 219u, 213u, 133u, 214u, 212u, 220u, 371u};
static const uint32_t avic_bacnet_required_structuredview[] = {75u, 77u, 79u, 208u, 211u, 371u};
static const uint32_t avic_bacnet_required_bitstringvalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_characterstringvalue[] = {75u, 77u, 79u, 85u, 111u, 371u};
static const uint32_t avic_bacnet_required_datepatternvalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_datevalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_datetimepatternvalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_datetimevalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_integervalue[] = {75u, 77u, 79u, 85u, 111u, 117u, 87u, 371u};
static const uint32_t avic_bacnet_required_largeanalogvalue[] = {75u, 77u, 79u, 85u, 111u, 117u, 371u};
static const uint32_t avic_bacnet_required_octetstringvalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_positiveintegervalue[] = {75u, 77u, 79u, 85u, 111u, 117u, 87u, 371u};
static const uint32_t avic_bacnet_required_timepatternvalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_timevalue[] = {75u, 77u, 79u, 85u, 111u, 87u, 371u};
static const uint32_t avic_bacnet_required_channel[] = {75u, 77u, 79u, 85u, 369u, 370u, 111u, 81u, 366u, 367u, 371u};
static const uint32_t avic_bacnet_required_lightingoutput[] = {75u, 77u, 79u, 85u, 164u, 380u, 378u, 111u, 81u, 373u, 377u, 386u, 374u, 375u, 376u, 87u, 104u, 381u, 371u};
static const avic_bacnet_object_type_metadata avic_bacnet_object_type_catalog[] = {
    {0u, "AnalogInput", avic_bacnet_required_analoginput, sizeof(avic_bacnet_required_analoginput) / sizeof(avic_bacnet_required_analoginput[0])},
    {1u, "AnalogOutput", avic_bacnet_required_analogoutput, sizeof(avic_bacnet_required_analogoutput) / sizeof(avic_bacnet_required_analogoutput[0])},
    {2u, "AnalogValue", avic_bacnet_required_analogvalue, sizeof(avic_bacnet_required_analogvalue) / sizeof(avic_bacnet_required_analogvalue[0])},
    {3u, "BinaryInput", avic_bacnet_required_binaryinput, sizeof(avic_bacnet_required_binaryinput) / sizeof(avic_bacnet_required_binaryinput[0])},
    {4u, "BinaryOutput", avic_bacnet_required_binaryoutput, sizeof(avic_bacnet_required_binaryoutput) / sizeof(avic_bacnet_required_binaryoutput[0])},
    {5u, "BinaryValue", avic_bacnet_required_binaryvalue, sizeof(avic_bacnet_required_binaryvalue) / sizeof(avic_bacnet_required_binaryvalue[0])},
    {6u, "Calendar", avic_bacnet_required_calendar, sizeof(avic_bacnet_required_calendar) / sizeof(avic_bacnet_required_calendar[0])},
    {7u, "Command", avic_bacnet_required_command, sizeof(avic_bacnet_required_command) / sizeof(avic_bacnet_required_command[0])},
    {8u, "Device", avic_bacnet_required_device, sizeof(avic_bacnet_required_device) / sizeof(avic_bacnet_required_device[0])},
    {9u, "EventEnrollment", avic_bacnet_required_eventenrollment, sizeof(avic_bacnet_required_eventenrollment) / sizeof(avic_bacnet_required_eventenrollment[0])},
    {10u, "File", avic_bacnet_required_file, sizeof(avic_bacnet_required_file) / sizeof(avic_bacnet_required_file[0])},
    {11u, "Group", avic_bacnet_required_group, sizeof(avic_bacnet_required_group) / sizeof(avic_bacnet_required_group[0])},
    {12u, "Loop", avic_bacnet_required_loop, sizeof(avic_bacnet_required_loop) / sizeof(avic_bacnet_required_loop[0])},
    {13u, "MultiStateInput", avic_bacnet_required_multistateinput, sizeof(avic_bacnet_required_multistateinput) / sizeof(avic_bacnet_required_multistateinput[0])},
    {14u, "MultiStateOutput", avic_bacnet_required_multistateoutput, sizeof(avic_bacnet_required_multistateoutput) / sizeof(avic_bacnet_required_multistateoutput[0])},
    {15u, "NotificationClass", avic_bacnet_required_notificationclass, sizeof(avic_bacnet_required_notificationclass) / sizeof(avic_bacnet_required_notificationclass[0])},
    {16u, "Program", avic_bacnet_required_program, sizeof(avic_bacnet_required_program) / sizeof(avic_bacnet_required_program[0])},
    {17u, "Schedule", avic_bacnet_required_schedule, sizeof(avic_bacnet_required_schedule) / sizeof(avic_bacnet_required_schedule[0])},
    {18u, "Averaging", avic_bacnet_required_averaging, sizeof(avic_bacnet_required_averaging) / sizeof(avic_bacnet_required_averaging[0])},
    {19u, "MultiStateValue", avic_bacnet_required_multistatevalue, sizeof(avic_bacnet_required_multistatevalue) / sizeof(avic_bacnet_required_multistatevalue[0])},
    {20u, "TrendLog", avic_bacnet_required_trendlog, sizeof(avic_bacnet_required_trendlog) / sizeof(avic_bacnet_required_trendlog[0])},
    {21u, "LifeSafetyPoint", avic_bacnet_required_lifesafetypoint, sizeof(avic_bacnet_required_lifesafetypoint) / sizeof(avic_bacnet_required_lifesafetypoint[0])},
    {22u, "LifeSafetyZone", avic_bacnet_required_lifesafetyzone, sizeof(avic_bacnet_required_lifesafetyzone) / sizeof(avic_bacnet_required_lifesafetyzone[0])},
    {23u, "Accumulator", avic_bacnet_required_accumulator, sizeof(avic_bacnet_required_accumulator) / sizeof(avic_bacnet_required_accumulator[0])},
    {24u, "PulseConverter", avic_bacnet_required_pulseconverter, sizeof(avic_bacnet_required_pulseconverter) / sizeof(avic_bacnet_required_pulseconverter[0])},
    {25u, "EventLog", avic_bacnet_required_eventlog, sizeof(avic_bacnet_required_eventlog) / sizeof(avic_bacnet_required_eventlog[0])},
    {27u, "TrendLogMultiple", avic_bacnet_required_trendlogmultiple, sizeof(avic_bacnet_required_trendlogmultiple) / sizeof(avic_bacnet_required_trendlogmultiple[0])},
    {28u, "LoadControl", avic_bacnet_required_loadcontrol, sizeof(avic_bacnet_required_loadcontrol) / sizeof(avic_bacnet_required_loadcontrol[0])},
    {29u, "StructuredView", avic_bacnet_required_structuredview, sizeof(avic_bacnet_required_structuredview) / sizeof(avic_bacnet_required_structuredview[0])},
    {39u, "BitStringValue", avic_bacnet_required_bitstringvalue, sizeof(avic_bacnet_required_bitstringvalue) / sizeof(avic_bacnet_required_bitstringvalue[0])},
    {40u, "CharacterStringValue", avic_bacnet_required_characterstringvalue, sizeof(avic_bacnet_required_characterstringvalue) / sizeof(avic_bacnet_required_characterstringvalue[0])},
    {41u, "DatePatternValue", avic_bacnet_required_datepatternvalue, sizeof(avic_bacnet_required_datepatternvalue) / sizeof(avic_bacnet_required_datepatternvalue[0])},
    {42u, "DateValue", avic_bacnet_required_datevalue, sizeof(avic_bacnet_required_datevalue) / sizeof(avic_bacnet_required_datevalue[0])},
    {43u, "DateTimePatternValue", avic_bacnet_required_datetimepatternvalue, sizeof(avic_bacnet_required_datetimepatternvalue) / sizeof(avic_bacnet_required_datetimepatternvalue[0])},
    {44u, "DateTimeValue", avic_bacnet_required_datetimevalue, sizeof(avic_bacnet_required_datetimevalue) / sizeof(avic_bacnet_required_datetimevalue[0])},
    {45u, "IntegerValue", avic_bacnet_required_integervalue, sizeof(avic_bacnet_required_integervalue) / sizeof(avic_bacnet_required_integervalue[0])},
    {46u, "LargeAnalogValue", avic_bacnet_required_largeanalogvalue, sizeof(avic_bacnet_required_largeanalogvalue) / sizeof(avic_bacnet_required_largeanalogvalue[0])},
    {47u, "OctetStringValue", avic_bacnet_required_octetstringvalue, sizeof(avic_bacnet_required_octetstringvalue) / sizeof(avic_bacnet_required_octetstringvalue[0])},
    {48u, "PositiveIntegerValue", avic_bacnet_required_positiveintegervalue, sizeof(avic_bacnet_required_positiveintegervalue) / sizeof(avic_bacnet_required_positiveintegervalue[0])},
    {49u, "TimePatternValue", avic_bacnet_required_timepatternvalue, sizeof(avic_bacnet_required_timepatternvalue) / sizeof(avic_bacnet_required_timepatternvalue[0])},
    {50u, "TimeValue", avic_bacnet_required_timevalue, sizeof(avic_bacnet_required_timevalue) / sizeof(avic_bacnet_required_timevalue[0])},
    {53u, "Channel", avic_bacnet_required_channel, sizeof(avic_bacnet_required_channel) / sizeof(avic_bacnet_required_channel[0])},
    {54u, "LightingOutput", avic_bacnet_required_lightingoutput, sizeof(avic_bacnet_required_lightingoutput) / sizeof(avic_bacnet_required_lightingoutput[0])},
};
static inline const avic_bacnet_object_type_metadata *
avic_bacnet_object_type_metadata_find(uint32_t object_type)
{
    for (size_t i = 0; i < sizeof(avic_bacnet_object_type_catalog) / sizeof(avic_bacnet_object_type_catalog[0]); ++i) {
        if (avic_bacnet_object_type_catalog[i].object_type == object_type) {
            return &avic_bacnet_object_type_catalog[i];
        }
    }
    return NULL;
}

/* PropertyInfo subset decoded from bacnet-rt.jar: objectTypes.xml and
 * PropertyInfo(XElem,int). Enum ASN properties force facet_control="enum";
 * otherwise c defaults to "no". This table covers the standard point types
 * used by Niagara Point Manager discovery and the associated facet rules. */
typedef struct {
    uint32_t object_type, property_id;
    int32_t asn_type;
    uint8_t required, extensible, facet;
    const char *name, *type, *facet_control;
    int32_t array_size; /* PropertyInfo.getSize(): -1 means variable/unspecified. */
} avic_bacnet_property_metadata;
static const avic_bacnet_property_metadata avic_bacnet_property_catalog[] = {
    {0u,85u,4,1u,0u,0u,"presentValue","","all",-1},
    {0u,117u,9,1u,1u,1u,"units","bacnet:BacnetEngineeringUnits","enum",-1},
    {0u,69u,4,0u,0u,1u,"minPresValue","","units",-1},
    {0u,65u,4,0u,0u,1u,"maxPresValue","","units",-1},
    {0u,106u,4,0u,0u,1u,"resolution","","units",-1},
    {1u,85u,4,1u,0u,0u,"presentValue","","all",-1},
    {1u,117u,9,1u,1u,1u,"units","bacnet:BacnetEngineeringUnits","enum",-1},
    {1u,69u,4,0u,0u,1u,"minPresValue","","units",-1},
    {1u,65u,4,0u,0u,1u,"maxPresValue","","units",-1},
    {1u,106u,4,0u,0u,1u,"resolution","","units",-1},
    {2u,85u,4,1u,0u,0u,"presentValue","","all",-1},
    {2u,117u,9,1u,1u,1u,"units","bacnet:BacnetEngineeringUnits","enum",-1},
    {2u,69u,4,0u,0u,1u,"minPresValue","","units",-1},
    {2u,65u,4,0u,0u,1u,"maxPresValue","","units",-1},
    {2u,106u,4,0u,0u,1u,"resolution","","units",-1},
    {3u,85u,9,1u,0u,0u,"presentValue","bacnet:BacnetBinaryPv","enum",-1},
    {3u,46u,7,0u,0u,1u,"inactiveText","","no",-1},
    {3u,4u,7,0u,0u,1u,"activeText","","no",-1},
    {4u,85u,9,1u,0u,0u,"presentValue","bacnet:BacnetBinaryPv","enum",-1},
    {4u,46u,7,0u,0u,1u,"inactiveText","","no",-1},
    {4u,4u,7,0u,0u,1u,"activeText","","no",-1},
    {5u,85u,9,1u,0u,0u,"presentValue","bacnet:BacnetBinaryPv","enum",-1},
    {5u,46u,7,0u,0u,1u,"inactiveText","","no",-1},
    {5u,4u,7,0u,0u,1u,"activeText","","no",-1},
    {13u,85u,2,1u,0u,0u,"presentValue","","all",-1},
    {13u,110u,-2,0u,0u,1u,"stateText","baja:String","no",-1},
    {14u,85u,2,1u,0u,0u,"presentValue","","all",-1},
    {14u,110u,-2,0u,0u,1u,"stateText","baja:String","no",-1},
    {19u,85u,2,1u,0u,0u,"presentValue","","all",-1},
    {19u,110u,-2,0u,0u,1u,"stateText","baja:String","no",-1},
    {1u,87u,-2,1u,0u,0u,"priorityArray","bacnet:BacnetPriorityValue","all",16},
    {2u,87u,-2,0u,0u,0u,"priorityArray","bacnet:BacnetPriorityValue","all",16},
    {4u,87u,-2,1u,0u,0u,"priorityArray","bacnet:BacnetPriorityValue","all",16},
    {5u,87u,-2,0u,0u,0u,"priorityArray","bacnet:BacnetPriorityValue","all",16},
    {14u,87u,-2,1u,0u,0u,"priorityArray","bacnet:BacnetPriorityValue","all",16},
    {19u,87u,-2,0u,0u,0u,"priorityArray","bacnet:BacnetPriorityValue","all",16},
};
static inline const avic_bacnet_property_metadata *
avic_bacnet_property_metadata_find(uint32_t object_type, uint32_t property_id)
{
    for (size_t i = 0; i < sizeof(avic_bacnet_property_catalog) /
            sizeof(avic_bacnet_property_catalog[0]); ++i) {
        const avic_bacnet_property_metadata *item = &avic_bacnet_property_catalog[i];
        if (item->object_type == object_type && item->property_id == property_id)
            return item;
    }
    return NULL;
}

#endif
