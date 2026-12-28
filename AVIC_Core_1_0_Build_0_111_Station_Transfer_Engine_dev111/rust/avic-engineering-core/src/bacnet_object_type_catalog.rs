//! Rust-owned Niagara BACnet objectTypes.xml required-property catalog.
//!
//! This replaces C-side object-type/property selection. C retains only APDU
//! and BACnet wire transport; Learn and Discover consume this metadata in Rust.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetObjectTypeMetadata {
    pub object_type: u32,
    pub name: &'static str,
    pub required_property_ids: &'static [u32],
}

const REQUIRED_ANALOGINPUT: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 117, 371];
const REQUIRED_ANALOGOUTPUT: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 117, 87, 104, 371];
const REQUIRED_ANALOGVALUE: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 117, 371];
const REQUIRED_BINARYINPUT: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 84, 371];
const REQUIRED_BINARYOUTPUT: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 84, 87, 104, 371];
const REQUIRED_BINARYVALUE: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 371];
const REQUIRED_CALENDAR: &[u32] = &[75, 77, 79, 85, 23, 371];
const REQUIRED_COMMAND: &[u32] = &[75, 77, 79, 85, 47, 9, 2, 371];
const REQUIRED_DEVICE: &[u32] = &[
    75, 77, 79, 112, 121, 120, 70, 44, 12, 98, 139, 97, 96, 76, 62, 107, 11, 73, 30, 155, 371,
];
const REQUIRED_EVENTENROLLMENT: &[u32] = &[
    75, 77, 79, 37, 72, 83, 78, 36, 35, 0, 17, 130, 353, 103, 111, 130, 371,
];
const REQUIRED_FILE: &[u32] = &[75, 77, 79, 43, 42, 71, 13, 99, 41, 371];
const REQUIRED_GROUP: &[u32] = &[75, 77, 79, 53, 85, 371];
const REQUIRED_LOOP: &[u32] = &[
    75, 77, 79, 85, 111, 36, 81, 82, 60, 19, 21, 20, 109, 108, 2, 88, 371,
];
const REQUIRED_MULTISTATEINPUT: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 74, 371];
const REQUIRED_MULTISTATEOUTPUT: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 74, 87, 104, 371];
const REQUIRED_NOTIFICATIONCLASS: &[u32] = &[75, 77, 79, 17, 86, 1, 102, 371];
const REQUIRED_PROGRAM: &[u32] = &[75, 77, 79, 92, 90, 111, 81, 371];
const REQUIRED_SCHEDULE: &[u32] = &[75, 77, 79, 85, 32, 174, 54, 88, 111, 103, 81, 371];
const REQUIRED_AVERAGING: &[u32] = &[75, 77, 79, 136, 125, 135, 146, 78, 371];
const REQUIRED_MULTISTATEVALUE: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 74, 371];
const REQUIRED_TRENDLOG: &[u32] = &[75, 77, 79, 133, 144, 126, 141, 145, 36, 197, 111, 371];
const REQUIRED_LIFESAFETYPOINT: &[u32] = &[
    75, 77, 79, 85, 164, 111, 36, 103, 81, 160, 175, 163, 161, 371,
];
const REQUIRED_LIFESAFETYZONE: &[u32] = &[
    75, 77, 79, 85, 164, 111, 36, 103, 81, 160, 175, 163, 161, 165, 371,
];
const REQUIRED_ACCUMULATOR: &[u32] = &[75, 77, 79, 85, 111, 36, 81, 187, 117, 65, 371];
const REQUIRED_PULSECONVERTER: &[u32] = &[
    75, 77, 79, 85, 111, 36, 81, 117, 188, 176, 177, 189, 179, 178, 371,
];
const REQUIRED_EVENTLOG: &[u32] = &[75, 77, 79, 111, 36, 133, 144, 126, 141, 145, 371];
const REQUIRED_TRENDLOGMULTIPLE: &[u32] = &[
    75, 77, 79, 111, 36, 133, 132, 197, 134, 144, 126, 141, 145, 371,
];
const REQUIRED_LOADCONTROL: &[u32] = &[
    75, 77, 79, 85, 111, 36, 218, 142, 219, 213, 133, 214, 212, 220, 371,
];
const REQUIRED_STRUCTUREDVIEW: &[u32] = &[75, 77, 79, 208, 211, 371];
const REQUIRED_BITSTRINGVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_CHARACTERSTRINGVALUE: &[u32] = &[75, 77, 79, 85, 111, 371];
const REQUIRED_DATEPATTERNVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_DATEVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_DATETIMEPATTERNVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_DATETIMEVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_INTEGERVALUE: &[u32] = &[75, 77, 79, 85, 111, 117, 87, 371];
const REQUIRED_LARGEANALOGVALUE: &[u32] = &[75, 77, 79, 85, 111, 117, 371];
const REQUIRED_OCTETSTRINGVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_POSITIVEINTEGERVALUE: &[u32] = &[75, 77, 79, 85, 111, 117, 87, 371];
const REQUIRED_TIMEPATTERNVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_TIMEVALUE: &[u32] = &[75, 77, 79, 85, 111, 87, 371];
const REQUIRED_CHANNEL: &[u32] = &[75, 77, 79, 85, 369, 370, 111, 81, 366, 367, 371];
const REQUIRED_LIGHTINGOUTPUT: &[u32] = &[
    75, 77, 79, 85, 164, 380, 378, 111, 81, 373, 377, 386, 374, 375, 376, 87, 104, 381, 371,
];

pub const BACNET_OBJECT_TYPE_CATALOG: &[BacnetObjectTypeMetadata] = &[
    BacnetObjectTypeMetadata {
        object_type: 0,
        name: "AnalogInput",
        required_property_ids: REQUIRED_ANALOGINPUT,
    },
    BacnetObjectTypeMetadata {
        object_type: 1,
        name: "AnalogOutput",
        required_property_ids: REQUIRED_ANALOGOUTPUT,
    },
    BacnetObjectTypeMetadata {
        object_type: 2,
        name: "AnalogValue",
        required_property_ids: REQUIRED_ANALOGVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 3,
        name: "BinaryInput",
        required_property_ids: REQUIRED_BINARYINPUT,
    },
    BacnetObjectTypeMetadata {
        object_type: 4,
        name: "BinaryOutput",
        required_property_ids: REQUIRED_BINARYOUTPUT,
    },
    BacnetObjectTypeMetadata {
        object_type: 5,
        name: "BinaryValue",
        required_property_ids: REQUIRED_BINARYVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 6,
        name: "Calendar",
        required_property_ids: REQUIRED_CALENDAR,
    },
    BacnetObjectTypeMetadata {
        object_type: 7,
        name: "Command",
        required_property_ids: REQUIRED_COMMAND,
    },
    BacnetObjectTypeMetadata {
        object_type: 8,
        name: "Device",
        required_property_ids: REQUIRED_DEVICE,
    },
    BacnetObjectTypeMetadata {
        object_type: 9,
        name: "EventEnrollment",
        required_property_ids: REQUIRED_EVENTENROLLMENT,
    },
    BacnetObjectTypeMetadata {
        object_type: 10,
        name: "File",
        required_property_ids: REQUIRED_FILE,
    },
    BacnetObjectTypeMetadata {
        object_type: 11,
        name: "Group",
        required_property_ids: REQUIRED_GROUP,
    },
    BacnetObjectTypeMetadata {
        object_type: 12,
        name: "Loop",
        required_property_ids: REQUIRED_LOOP,
    },
    BacnetObjectTypeMetadata {
        object_type: 13,
        name: "MultiStateInput",
        required_property_ids: REQUIRED_MULTISTATEINPUT,
    },
    BacnetObjectTypeMetadata {
        object_type: 14,
        name: "MultiStateOutput",
        required_property_ids: REQUIRED_MULTISTATEOUTPUT,
    },
    BacnetObjectTypeMetadata {
        object_type: 15,
        name: "NotificationClass",
        required_property_ids: REQUIRED_NOTIFICATIONCLASS,
    },
    BacnetObjectTypeMetadata {
        object_type: 16,
        name: "Program",
        required_property_ids: REQUIRED_PROGRAM,
    },
    BacnetObjectTypeMetadata {
        object_type: 17,
        name: "Schedule",
        required_property_ids: REQUIRED_SCHEDULE,
    },
    BacnetObjectTypeMetadata {
        object_type: 18,
        name: "Averaging",
        required_property_ids: REQUIRED_AVERAGING,
    },
    BacnetObjectTypeMetadata {
        object_type: 19,
        name: "MultiStateValue",
        required_property_ids: REQUIRED_MULTISTATEVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 20,
        name: "TrendLog",
        required_property_ids: REQUIRED_TRENDLOG,
    },
    BacnetObjectTypeMetadata {
        object_type: 21,
        name: "LifeSafetyPoint",
        required_property_ids: REQUIRED_LIFESAFETYPOINT,
    },
    BacnetObjectTypeMetadata {
        object_type: 22,
        name: "LifeSafetyZone",
        required_property_ids: REQUIRED_LIFESAFETYZONE,
    },
    BacnetObjectTypeMetadata {
        object_type: 23,
        name: "Accumulator",
        required_property_ids: REQUIRED_ACCUMULATOR,
    },
    BacnetObjectTypeMetadata {
        object_type: 24,
        name: "PulseConverter",
        required_property_ids: REQUIRED_PULSECONVERTER,
    },
    BacnetObjectTypeMetadata {
        object_type: 25,
        name: "EventLog",
        required_property_ids: REQUIRED_EVENTLOG,
    },
    BacnetObjectTypeMetadata {
        object_type: 27,
        name: "TrendLogMultiple",
        required_property_ids: REQUIRED_TRENDLOGMULTIPLE,
    },
    BacnetObjectTypeMetadata {
        object_type: 28,
        name: "LoadControl",
        required_property_ids: REQUIRED_LOADCONTROL,
    },
    BacnetObjectTypeMetadata {
        object_type: 29,
        name: "StructuredView",
        required_property_ids: REQUIRED_STRUCTUREDVIEW,
    },
    BacnetObjectTypeMetadata {
        object_type: 39,
        name: "BitStringValue",
        required_property_ids: REQUIRED_BITSTRINGVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 40,
        name: "CharacterStringValue",
        required_property_ids: REQUIRED_CHARACTERSTRINGVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 41,
        name: "DatePatternValue",
        required_property_ids: REQUIRED_DATEPATTERNVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 42,
        name: "DateValue",
        required_property_ids: REQUIRED_DATEVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 43,
        name: "DateTimePatternValue",
        required_property_ids: REQUIRED_DATETIMEPATTERNVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 44,
        name: "DateTimeValue",
        required_property_ids: REQUIRED_DATETIMEVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 45,
        name: "IntegerValue",
        required_property_ids: REQUIRED_INTEGERVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 46,
        name: "LargeAnalogValue",
        required_property_ids: REQUIRED_LARGEANALOGVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 47,
        name: "OctetStringValue",
        required_property_ids: REQUIRED_OCTETSTRINGVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 48,
        name: "PositiveIntegerValue",
        required_property_ids: REQUIRED_POSITIVEINTEGERVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 49,
        name: "TimePatternValue",
        required_property_ids: REQUIRED_TIMEPATTERNVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 50,
        name: "TimeValue",
        required_property_ids: REQUIRED_TIMEVALUE,
    },
    BacnetObjectTypeMetadata {
        object_type: 53,
        name: "Channel",
        required_property_ids: REQUIRED_CHANNEL,
    },
    BacnetObjectTypeMetadata {
        object_type: 54,
        name: "LightingOutput",
        required_property_ids: REQUIRED_LIGHTINGOUTPUT,
    },
];

pub fn find(object_type: u32) -> Option<&'static BacnetObjectTypeMetadata> {
    BACNET_OBJECT_TYPE_CATALOG
        .iter()
        .find(|item| item.object_type == object_type)
}

pub fn required_property_ids(object_type: u32) -> Option<&'static [u32]> {
    find(object_type).map(|item| item.required_property_ids)
}

pub fn is_point_object_type(object_type: u32) -> bool {
    matches!(object_type, 0..=5 | 13 | 14 | 19)
}
