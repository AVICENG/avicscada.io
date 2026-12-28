//! Niagara-derived BACnet Notification Class and Event Enrollment models.
//!
//! The Niagara archive exposes distinct NotificationClass and EventEnrollment
//! descriptors plus independent Creator/Deletor components. AVIC keeps these
//! as separate typed engineering resources. This module validates descriptor
//! configuration and cross-object references, evaluates explicit event-state
//! transitions, and owns the bounded serializable recipient-delivery outbox.
//! BACnet EventNotification APDU encoding, invoke/TSM correlation, durable
//! Station journal ownership, and network delivery belong to Runtime/Worker.

use crate::bacnet_server_contract::{BacnetObjectId, BacnetServerComponentBinding};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const BACNET_EVENT_SCHEMA_VERSION: u16 = 1;
pub const BACNET_MAX_OBJECT_INSTANCE: u32 = 4_194_302;
const MAX_RECIPIENTS_PER_CLASS: usize = 256;
/// Bound Station-owned alarm delivery state, including recent terminal receipts.
const MAX_EVENT_NOTIFICATION_DELIVERIES: usize = 16_384;
const MAX_STATE_VALUES: usize = 256;
/// BACnet property identifiers are encoded as 22-bit unsigned values.
pub const BACNET_MAX_PROPERTY_IDENTIFIER: u32 = 4_194_303;

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 255
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetEventTransition {
    ToOffnormal,
    ToFault,
    ToNormal,
}

impl BacnetEventTransition {
    pub const fn mask(self) -> u8 {
        match self {
            Self::ToOffnormal => 0b001,
            Self::ToFault => 0b010,
            Self::ToNormal => 0b100,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetNotificationRecipient {
    /// BACnet destination Device object instance.
    pub device_instance: u32,
    /// BACnet process identifier selected by the recipient application.
    pub process_identifier: u32,
    /// Monday through Sunday in bits 0 through 6; zero means no valid day.
    pub valid_days_mask: u8,
    /// Minutes after midnight, inclusive.
    pub from_minutes: u16,
    #[serde(default)]
    pub from_seconds: u8,
    #[serde(default)]
    pub from_hundredths: u8,
    /// Minutes after midnight, inclusive.
    pub to_minutes: u16,
    #[serde(default)]
    pub to_seconds: u8,
    #[serde(default)]
    pub to_hundredths: u8,
    /// Bit mask: offnormal=1, fault=2, normal=4.
    pub transitions_mask: u8,
    pub issue_confirmed_notifications: bool,
}

impl BacnetNotificationRecipient {
    pub fn validate(&self) -> Result<(), BacnetEventError> {
        if self.device_instance > BACNET_MAX_OBJECT_INSTANCE
            || self.valid_days_mask == 0
            || self.valid_days_mask & !0x7f != 0
            || self.from_minutes > 1_439
            || self.to_minutes > 1_439
            || self.from_seconds > 59
            || self.to_seconds > 59
            || self.from_hundredths > 99
            || self.to_hundredths > 99
            || self.transitions_mask == 0
            || self.transitions_mask & !0x07 != 0
        {
            return Err(BacnetEventError::InvalidRecipient);
        }
        Ok(())
    }

    /// Niagara BAlarmRecipient.accept() filtering for a BACnet alarm record.
    /// weekday_index is Monday=0 through Sunday=6; minute_of_day is 0..=1439.
    /// BTimeRange treats end=00:00 as the end of the day and permits ranges
    /// crossing midnight. The weekday check is against the alarm timestamp's
    /// weekday, independently of the time-range wraparound.
    pub fn accepts_at(
        &self,
        weekday_index: u8,
        minute_of_day: u16,
        transition: BacnetEventTransition,
    ) -> bool {
        self.accepts_at_time(weekday_index, minute_of_day, 0, 0, transition)
    }

    /// Full BACnet Time precision used by Niagara BTimeRange. Time is
    /// inclusive and can cross midnight; weekday filtering is independent.
    pub fn accepts_at_time(
        &self,
        weekday_index: u8,
        minute_of_day: u16,
        second: u8,
        hundredths: u8,
        transition: BacnetEventTransition,
    ) -> bool {
        if weekday_index > 6 || minute_of_day > 1_439 || second > 59 || hundredths > 99 {
            return false;
        }
        if self.transitions_mask & transition.mask() == 0 {
            return false;
        }
        let to_centiseconds = |minutes: u16, seconds: u8, fractions: u8| {
            (u64::from(minutes) * 60 + u64::from(seconds)) * 100 + u64::from(fractions)
        };
        let from = to_centiseconds(self.from_minutes, self.from_seconds, self.from_hundredths);
        let to = to_centiseconds(self.to_minutes, self.to_seconds, self.to_hundredths);
        let current = to_centiseconds(minute_of_day, second, hundredths);
        let previous_weekday = (weekday_index + 6) % 7;
        let (in_window, active_weekday) = if from == to {
            (true, weekday_index)
        } else if to == 0 {
            if from == 0 || current >= from {
                (true, weekday_index)
            } else if current == 0 {
                (true, previous_weekday)
            } else {
                (false, weekday_index)
            }
        } else if from < to {
            (current >= from && current <= to, weekday_index)
        } else if current >= from {
            (true, weekday_index)
        } else if current <= to {
            (true, previous_weekday)
        } else {
            (false, weekday_index)
        };
        in_window && self.valid_days_mask & (1u8 << active_weekday) != 0
    }
}

/// Niagara BBacnetNotificationClassDescriptor equivalent.
/// Priority and acknowledgement masks are stored independently from recipients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetNotificationClassDescriptor {
    pub id: BacnetObjectId,
    pub object_name: String,
    pub description: String,
    pub component: BacnetServerComponentBinding,
    /// Priority order is offnormal, fault, normal.
    pub priorities: [u8; 3],
    /// Bit mask: offnormal=1, fault=2, normal=4.
    pub ack_required_mask: u8,
    pub recipients: Vec<BacnetNotificationRecipient>,
    pub folder_id: Option<String>,
    pub revision: u64,
}

impl BacnetNotificationClassDescriptor {
    pub fn descriptor_slot_name(&self) -> String {
        format!("notificationClass_{}", self.id.instance)
    }

    /// Returns the configured BACnet priority for the selected transition.
    /// NotificationClass.Priority is ordered Offnormal, Fault, Normal.
    pub fn priority_for(&self, transition: BacnetEventTransition) -> u8 {
        self.priorities[match transition {
            BacnetEventTransition::ToOffnormal => 0,
            BacnetEventTransition::ToFault => 1,
            BacnetEventTransition::ToNormal => 2,
        }]
    }

    /// Whether this transition requires an explicit BACnet alarm acknowledgement.
    pub fn acknowledgement_required_for(&self, transition: BacnetEventTransition) -> bool {
        self.ack_required_mask & transition.mask() != 0
    }

    /// Selects recipients using Niagara's valid-day, time-range and transition
    /// filtering. Confirmed/unconfirmed delivery remains a per-recipient
    /// transport decision through issue_confirmed_notifications.
    pub fn recipients_for_transition_at_time(
        &self,
        weekday_index: u8,
        minute_of_day: u16,
        second: u8,
        hundredths: u8,
        transition: BacnetEventTransition,
    ) -> Vec<&BacnetNotificationRecipient> {
        self.recipients
            .iter()
            .filter(|recipient| {
                recipient.accepts_at_time(
                    weekday_index,
                    minute_of_day,
                    second,
                    hundredths,
                    transition,
                )
            })
            .collect()
    }

    pub fn recipients_for_transition_at(
        &self,
        weekday_index: u8,
        minute_of_day: u16,
        transition: BacnetEventTransition,
    ) -> Vec<&BacnetNotificationRecipient> {
        self.recipients
            .iter()
            .filter(|recipient| recipient.accepts_at(weekday_index, minute_of_day, transition))
            .collect()
    }

    pub fn validate(&self) -> Result<(), BacnetEventError> {
        if self.id.object_type != 15 || self.id.instance > BACNET_MAX_OBJECT_INSTANCE {
            return Err(BacnetEventError::InvalidObjectIdentifier);
        }
        if !valid_name(&self.object_name) || self.revision == 0 {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        // BACnet NotificationClass.Priority contains three priority
        // levels, each constrained to the standard command priority range
        // 1..=16. Reject zero and out-of-range values before persistence.
        if self
            .priorities
            .iter()
            .any(|priority| !(1..=16).contains(priority))
        {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        if self.ack_required_mask & !0x07 != 0 {
            return Err(BacnetEventError::InvalidTransitionMask);
        }
        if self.recipients.len() > MAX_RECIPIENTS_PER_CLASS {
            return Err(BacnetEventError::TooManyRecipients);
        }
        if self.folder_id.as_ref().is_some_and(|id| !valid_name(id)) {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        validate_component(&self.component)?;
        let mut identities = BTreeSet::new();
        for recipient in &self.recipients {
            recipient.validate()?;
            if !identities.insert((recipient.device_instance, recipient.process_identifier)) {
                return Err(BacnetEventError::DuplicateRecipient);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetEventType {
    ChangeOfBitstring,
    ChangeOfState,
    ChangeOfValue,
    ChangeOfLifeSafety,
    CommandFailure,
    FloatingLimit,
    OutOfRange,
    BufferReady,
    UnsignedRange,
    AccessEvent,
    DoubleOutOfRange,
    SignedOutOfRange,
    UnsignedOutOfRange,
    ChangeOfCharacterString,
    ChangeOfStatusFlags,
}

/// Highest value representable by the 10-bit BACnet Object_Identifier type field.
pub const BACNET_MAX_OBJECT_TYPE: u16 = 1_023;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetNotifyType {
    Alarm,
    Event,
    AckNotification,
}

/// A BACnet CharacterString retained with its encoding selector and bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventCharacterStringValue {
    pub encoding: u8,
    pub bytes: Vec<u8>,
}

/// One BACnet BitString in Niagara ChangeOfBitstring's value list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventBitStringValue {
    pub unused_bits: u8,
    pub bytes: Vec<u8>,
}

/// A BACnet PropertyStates CHOICE value carried by Niagara ChangeOfState.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetEventPropertyStateValue {
    Boolean(bool),
    Unsigned(u64),
    Enumerated(u32),
}

/// Retains the PropertyStates CHOICE discriminator instead of coercing every
/// state to an integer. Niagara defines choice 0 as Boolean, choice 11 as
/// Unsigned, and the remaining standard choices as Enumerated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventPropertyState {
    pub choice: u32,
    pub value: BacnetEventPropertyStateValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetEventParameters {
    None,
    /// Niagara Event_Parameter CHOICE 0: ChangeOfBitstring.
    ChangeOfBitstring {
        #[serde(default)]
        time_delay_seconds: u32,
        bitmask_unused_bits: u8,
        bitmask: Vec<u8>,
        list_of_bitstring_values: Vec<BacnetEventBitStringValue>,
    },
    /// Niagara Event_Parameter CHOICE 3: CommandFailure.
    CommandFailure {
        #[serde(default)]
        time_delay_seconds: u32,
        feedback_property_reference: BacnetEventDeviceObjectPropertyReference,
    },
    /// Niagara Event_Parameter CHOICE 11: UnsignedRange.
    UnsignedRange {
        #[serde(default)]
        time_delay_seconds: u32,
        low_limit: u32,
        high_limit: u32,
    },
    /// Niagara Event_Parameter CHOICE 8: ChangeOfLifeSafety.
    ChangeOfLifeSafety {
        #[serde(default)]
        time_delay_seconds: u32,
        list_of_life_safety_alarm_values: Vec<u32>,
        list_of_alarm_values: Vec<u32>,
        mode_property_reference: BacnetEventDeviceObjectPropertyReference,
    },
    /// Niagara Event_Parameter CHOICE 10 (and deprecated CHOICE 7): BufferReady.
    BufferReady {
        notification_threshold: u32,
        previous_notification_count: u32,
    },
    ChangeOfValue {
        /// Niagara/BACnet Event_Parameter timeDelay, in seconds.
        /// Older Station snapshots omitted this field and default to zero.
        #[serde(default)]
        time_delay_seconds: u32,
        increment: f64,
    },
    /// Niagara Event_Parameter CHOICE 17: ChangeOfCharacterString.
    ChangeOfCharacterString {
        #[serde(default)]
        time_delay_seconds: u32,
        alarm_values: Vec<BacnetEventCharacterStringValue>,
    },
    /// Niagara Event_Parameter CHOICE 18: ChangeOfStatusFlags.
    ChangeOfStatusFlags {
        #[serde(default)]
        time_delay_seconds: u32,
        selected_flags: BacnetEventBitStringValue,
    },
    /// Niagara COV criterion 0: selected bit changes instead of a REAL increment.
    ChangeOfValueBitmask {
        #[serde(default)]
        time_delay_seconds: u32,
        unused_bits: u8,
        bitmask: Vec<u8>,
    },
    ChangeOfState {
        /// Niagara/BACnet Event_Parameter timeDelay, in seconds.
        #[serde(default)]
        time_delay_seconds: u32,
        /// Legacy integer-only state list retained for old Station snapshots.
        #[serde(default)]
        monitored_states: Vec<u32>,
        /// Lossless typed PropertyStates values for newly learned objects.
        #[serde(default)]
        property_states: Vec<BacnetEventPropertyState>,
    },
    OutOfRange {
        /// Niagara/BACnet Event_Parameter timeDelay, in seconds.
        /// Older Station snapshots omitted this field and default to zero.
        #[serde(default)]
        time_delay_seconds: u32,
        low_limit: f64,
        high_limit: f64,
        deadband: f64,
    },
    FloatingLimit {
        reference: f64,
        setpoint: f64,
        error_limit: f64,
    },
    /// Lossless Niagara FloatingLimit representation. The legacy scalar
    /// variant above remains readable for older Station snapshots.
    FloatingLimitSetpoint {
        time_delay_seconds: u32,
        setpoint_reference: BacnetEventDeviceObjectPropertyReference,
        low_diff_limit: f64,
        high_diff_limit: f64,
        deadband: f64,
    },
}

impl BacnetEventParameters {
    pub fn validate_for(&self, event_type: BacnetEventType) -> Result<(), BacnetEventError> {
        let valid = match (event_type, self) {
            (
                BacnetEventType::UnsignedRange,
                Self::UnsignedRange {
                    low_limit,
                    high_limit,
                    ..
                },
            ) => low_limit <= high_limit,
            (
                BacnetEventType::ChangeOfLifeSafety,
                Self::ChangeOfLifeSafety {
                    list_of_life_safety_alarm_values,
                    list_of_alarm_values,
                    mode_property_reference,
                    ..
                },
            ) => {
                list_of_life_safety_alarm_values.len() <= MAX_STATE_VALUES
                    && list_of_alarm_values.len() <= MAX_STATE_VALUES
                    && list_of_life_safety_alarm_values
                        .iter()
                        .all(|value| *value <= 65_535)
                    && list_of_alarm_values.iter().all(|value| *value <= 65_535)
                    && mode_property_reference.object.instance <= BACNET_MAX_OBJECT_INSTANCE
                    && mode_property_reference.object.object_type <= BACNET_MAX_OBJECT_TYPE
                    && mode_property_reference.property_identifier <= BACNET_MAX_PROPERTY_IDENTIFIER
                    && mode_property_reference
                        .device_instance
                        .is_none_or(|instance| instance <= BACNET_MAX_OBJECT_INSTANCE)
            }
            (BacnetEventType::BufferReady, Self::BufferReady { .. }) => true,
            (
                BacnetEventType::CommandFailure,
                Self::CommandFailure {
                    feedback_property_reference,
                    ..
                },
            ) => {
                feedback_property_reference.object.instance <= BACNET_MAX_OBJECT_INSTANCE
                    && feedback_property_reference.object.object_type <= BACNET_MAX_OBJECT_TYPE
                    && feedback_property_reference.property_identifier
                        <= BACNET_MAX_PROPERTY_IDENTIFIER
                    && feedback_property_reference
                        .device_instance
                        .is_none_or(|instance| instance <= BACNET_MAX_OBJECT_INSTANCE)
            }
            (
                BacnetEventType::ChangeOfCharacterString,
                Self::ChangeOfCharacterString { alarm_values, .. },
            ) => {
                alarm_values.len() <= MAX_STATE_VALUES
                    && alarm_values.iter().all(|value| value.bytes.len() <= 4096)
            }
            (
                BacnetEventType::ChangeOfStatusFlags,
                Self::ChangeOfStatusFlags { selected_flags, .. },
            ) => {
                selected_flags.unused_bits == 4
                    && selected_flags.bytes.len() == 1
                    && selected_flags.bytes[0] & 0x0f == 0
            }
            (
                BacnetEventType::ChangeOfBitstring,
                Self::ChangeOfBitstring {
                    bitmask_unused_bits,
                    bitmask,
                    list_of_bitstring_values,
                    ..
                },
            ) => {
                let valid_bits = |unused_bits: u8, bytes: &[u8]| {
                    unused_bits <= 7
                        && (bytes.is_empty() && unused_bits == 0
                            || !bytes.is_empty()
                                && (unused_bits == 0
                                    || bytes.last().is_some_and(|last| {
                                        last & ((1u8 << unused_bits) - 1) == 0
                                    })))
                };
                valid_bits(*bitmask_unused_bits, bitmask)
                    && list_of_bitstring_values.len() <= MAX_STATE_VALUES
                    && list_of_bitstring_values
                        .iter()
                        .all(|value| valid_bits(value.unused_bits, &value.bytes))
            }
            (BacnetEventType::ChangeOfValue, Self::ChangeOfValue { increment, .. }) => {
                increment.is_finite() && *increment >= 0.0
            }
            (
                BacnetEventType::ChangeOfValue,
                Self::ChangeOfValueBitmask {
                    unused_bits,
                    bitmask,
                    ..
                },
            ) => {
                *unused_bits <= 7
                    && bitmask.len() <= 32
                    && (bitmask.is_empty() && *unused_bits == 0
                        || !bitmask.is_empty()
                            && (*unused_bits == 0
                                || bitmask
                                    .last()
                                    .is_some_and(|last| last & ((1u8 << *unused_bits) - 1) == 0)))
            }
            (
                BacnetEventType::ChangeOfState,
                Self::ChangeOfState {
                    monitored_states,
                    property_states,
                    ..
                },
            ) => {
                let legacy_valid = !monitored_states.is_empty()
                    && monitored_states.len() <= MAX_STATE_VALUES
                    && monitored_states
                        .iter()
                        .copied()
                        .collect::<BTreeSet<_>>()
                        .len()
                        == monitored_states.len();
                let typed_valid = property_states.len() <= MAX_STATE_VALUES
                    && property_states
                        .iter()
                        .map(|state| (state.choice, state.value.clone()))
                        .collect::<BTreeSet<_>>()
                        .len()
                        == property_states.len()
                    && property_states
                        .iter()
                        .all(|state| match (&state.choice, &state.value) {
                            (0, BacnetEventPropertyStateValue::Boolean(_)) => true,
                            (11, BacnetEventPropertyStateValue::Unsigned(_)) => true,
                            (1..=40, BacnetEventPropertyStateValue::Enumerated(_))
                                if state.choice != 11 =>
                            {
                                true
                            }
                            _ => false,
                        });
                legacy_valid || typed_valid
            }
            (
                BacnetEventType::OutOfRange
                | BacnetEventType::DoubleOutOfRange
                | BacnetEventType::SignedOutOfRange
                | BacnetEventType::UnsignedOutOfRange,
                Self::OutOfRange {
                    time_delay_seconds: _,
                    low_limit,
                    high_limit,
                    deadband,
                },
            ) => {
                low_limit.is_finite()
                    && high_limit.is_finite()
                    && deadband.is_finite()
                    && low_limit < high_limit
                    && *deadband >= 0.0
            }
            (
                BacnetEventType::FloatingLimit,
                Self::FloatingLimit {
                    reference,
                    setpoint,
                    error_limit,
                },
            ) => {
                reference.is_finite()
                    && setpoint.is_finite()
                    && error_limit.is_finite()
                    && *error_limit >= 0.0
            }
            (
                BacnetEventType::FloatingLimit,
                Self::FloatingLimitSetpoint {
                    setpoint_reference,
                    low_diff_limit,
                    high_diff_limit,
                    deadband,
                    ..
                },
            ) => {
                setpoint_reference.object.instance <= BACNET_MAX_OBJECT_INSTANCE
                    && setpoint_reference.object.object_type <= BACNET_MAX_OBJECT_TYPE
                    && setpoint_reference.property_identifier <= BACNET_MAX_PROPERTY_IDENTIFIER
                    && setpoint_reference
                        .device_instance
                        .is_none_or(|instance| instance <= BACNET_MAX_OBJECT_INSTANCE)
                    && low_diff_limit.is_finite()
                    && high_diff_limit.is_finite()
                    && deadband.is_finite()
                    && *low_diff_limit >= 0.0
                    && *high_diff_limit >= 0.0
                    && *deadband >= 0.0
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(BacnetEventError::EventParameterMismatch)
        }
    }
}

/// Niagara BACnet DeviceObjectPropertyReference used by FloatingLimit and CommandFailure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventDeviceObjectPropertyReference {
    pub object: BacnetObjectId,
    pub property_identifier: u32,
    pub array_index: Option<u32>,
    pub device_instance: Option<u32>,
}

impl BacnetEventDeviceObjectPropertyReference {
    /// Stable key used to correlate a referenced BACnet property with the
    /// Station Point Runtime snapshot. It includes optional Device and array
    /// selectors so references cannot alias one another.
    pub fn station_snapshot_key(&self) -> String {
        format!(
            "device={};object={}:{};property={};array={}",
            self.device_instance
                .map_or_else(|| "-".to_owned(), |value| value.to_string()),
            self.object.object_type,
            self.object.instance,
            self.property_identifier,
            self.array_index
                .map_or_else(|| "-".to_owned(), |value| value.to_string()),
        )
    }
}

/// BACnet Property_Reference for the monitored source object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventPropertyReference {
    pub property_identifier: u32,
    pub array_index: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventEnrollmentDescriptor {
    pub id: BacnetObjectId,
    pub object_name: String,
    pub description: String,
    pub component: BacnetServerComponentBinding,
    pub monitored_object: BacnetObjectId,
    pub monitored_property: BacnetEventPropertyReference,
    pub event_type: BacnetEventType,
    pub event_parameters: BacnetEventParameters,
    pub notification_class: BacnetObjectId,
    pub notify_type: BacnetNotifyType,
    /// BACnet Event_Detection_Enable (property 353). Niagara's
    /// EventEnrollment Creator persists this independently from Event_Enable.
    /// Missing values in older Station snapshots default to disabled.
    #[serde(default)]
    pub event_detection_enable: bool,
    /// Bit mask: offnormal=1, fault=2, normal=4.
    pub event_enable_mask: u8,
    pub folder_id: Option<String>,
    pub revision: u64,
}

impl BacnetEventEnrollmentDescriptor {
    pub fn descriptor_slot_name(&self) -> String {
        format!("eventEnrollment{}", self.id.instance)
    }

    /// Event_Detection_Enable gates evaluation of the monitored condition.
    /// Keep it separate from Event_Enable: the latter only selects which
    /// detected transitions are eligible to generate notifications.
    pub const fn detection_enabled(&self) -> bool {
        self.event_detection_enable
    }

    /// Whether a detected transition is enabled for notification by this
    /// EventEnrollment. Detection itself may still update Event_State when
    /// this returns false; callers must not conflate the two BACnet controls.
    pub const fn notification_enabled_for(&self, transition: BacnetEventTransition) -> bool {
        self.event_enable_mask & transition.mask() != 0
    }

    pub fn validate(&self) -> Result<(), BacnetEventError> {
        // BACnet Object_Identifier packs a 10-bit object type and a
        // 22-bit instance. The monitored object is remote and may use any
        // standard or proprietary object type, but values outside that wire
        // domain must never enter the Station model.
        if self.id.object_type != 9
            || self.id.instance > BACNET_MAX_OBJECT_INSTANCE
            || self.monitored_object.object_type > BACNET_MAX_OBJECT_TYPE
            || self.monitored_object.instance > BACNET_MAX_OBJECT_INSTANCE
            || self.monitored_property.property_identifier > BACNET_MAX_PROPERTY_IDENTIFIER
            || self.notification_class.object_type != 15
            || self.notification_class.instance > BACNET_MAX_OBJECT_INSTANCE
        {
            return Err(BacnetEventError::InvalidObjectIdentifier);
        }
        if !valid_name(&self.object_name) || self.revision == 0 {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        if self.event_enable_mask & !0x07 != 0 {
            return Err(BacnetEventError::InvalidTransitionMask);
        }
        if self.folder_id.as_ref().is_some_and(|id| !valid_name(id)) {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        validate_component(&self.component)?;
        self.event_parameters.validate_for(self.event_type)
    }
}

fn validate_component(binding: &BacnetServerComponentBinding) -> Result<(), BacnetEventError> {
    if !valid_name(&binding.station_id)
        || !valid_name(&binding.component_id)
        || binding.generation == 0
    {
        return Err(BacnetEventError::InvalidComponentBinding);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetNotificationClassTable {
    pub schema_version: u16,
    pub descriptors: BTreeMap<u32, BacnetNotificationClassDescriptor>,
}

impl Default for BacnetNotificationClassTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_EVENT_SCHEMA_VERSION,
            descriptors: BTreeMap::new(),
        }
    }
}

impl BacnetNotificationClassTable {
    /// Atomically replace the complete Niagara NotificationClass projection.
    /// The candidate table is validated in isolation; the live table remains
    /// unchanged if any descriptor, object key, or name is invalid.
    pub fn replace_all(
        &mut self,
        descriptors: Vec<BacnetNotificationClassDescriptor>,
    ) -> Result<(), BacnetEventError> {
        let mut candidate = Self {
            schema_version: BACNET_EVENT_SCHEMA_VERSION,
            descriptors: BTreeMap::new(),
        };
        for descriptor in descriptors {
            candidate.insert(descriptor)?;
        }
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }

    pub fn insert(
        &mut self,
        descriptor: BacnetNotificationClassDescriptor,
    ) -> Result<(), BacnetEventError> {
        descriptor.validate()?;
        if self.descriptors.contains_key(&descriptor.id.instance) {
            return Err(BacnetEventError::DuplicateObject);
        }
        if self
            .descriptors
            .values()
            .any(|item| item.object_name == descriptor.object_name)
        {
            return Err(BacnetEventError::DuplicateObjectName);
        }
        self.descriptors.insert(descriptor.id.instance, descriptor);
        Ok(())
    }

    pub fn remove(
        &mut self,
        instance: u32,
    ) -> Result<BacnetNotificationClassDescriptor, BacnetEventError> {
        self.descriptors
            .remove(&instance)
            .ok_or(BacnetEventError::UnknownObject)
    }

    pub fn validate(&self) -> Result<(), BacnetEventError> {
        if self.schema_version != BACNET_EVENT_SCHEMA_VERSION {
            return Err(BacnetEventError::UnsupportedSchemaVersion);
        }
        let mut names = BTreeSet::new();
        for (instance, descriptor) in &self.descriptors {
            descriptor.validate()?;
            if *instance != descriptor.id.instance || !names.insert(descriptor.object_name.as_str())
            {
                return Err(BacnetEventError::ObjectKeyOrNameMismatch);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventEnrollmentTable {
    pub schema_version: u16,
    pub descriptors: BTreeMap<u32, BacnetEventEnrollmentDescriptor>,
}

impl Default for BacnetEventEnrollmentTable {
    fn default() -> Self {
        Self {
            schema_version: BACNET_EVENT_SCHEMA_VERSION,
            descriptors: BTreeMap::new(),
        }
    }
}

impl BacnetEventEnrollmentTable {
    /// Atomically replace EventEnrollment objects against one validated
    /// NotificationClass snapshot. This is the Station-side batch import path
    /// used by Niagara-style creators and bulk engineering transfers.
    pub fn replace_all(
        &mut self,
        descriptors: Vec<BacnetEventEnrollmentDescriptor>,
        notification_classes: &BacnetNotificationClassTable,
    ) -> Result<(), BacnetEventError> {
        notification_classes.validate()?;
        let mut candidate = Self {
            schema_version: BACNET_EVENT_SCHEMA_VERSION,
            descriptors: BTreeMap::new(),
        };
        for descriptor in descriptors {
            candidate.insert(descriptor, notification_classes)?;
        }
        candidate.validate(notification_classes)?;
        *self = candidate;
        Ok(())
    }

    pub fn insert(
        &mut self,
        descriptor: BacnetEventEnrollmentDescriptor,
        notification_classes: &BacnetNotificationClassTable,
    ) -> Result<(), BacnetEventError> {
        descriptor.validate()?;
        // EventEnrollment depends on a valid NotificationClass table, not
        // merely on a matching instance key. Reject corrupt/unsupported
        // class projections before accepting a dependent object.
        notification_classes.validate()?;
        if !notification_classes
            .descriptors
            .contains_key(&descriptor.notification_class.instance)
        {
            return Err(BacnetEventError::MissingNotificationClass);
        }
        if self.descriptors.contains_key(&descriptor.id.instance) {
            return Err(BacnetEventError::DuplicateObject);
        }
        if self
            .descriptors
            .values()
            .any(|item| item.object_name == descriptor.object_name)
        {
            return Err(BacnetEventError::DuplicateObjectName);
        }
        self.descriptors.insert(descriptor.id.instance, descriptor);
        Ok(())
    }

    pub fn remove(
        &mut self,
        instance: u32,
    ) -> Result<BacnetEventEnrollmentDescriptor, BacnetEventError> {
        self.descriptors
            .remove(&instance)
            .ok_or(BacnetEventError::UnknownObject)
    }

    pub fn validate(
        &self,
        notification_classes: &BacnetNotificationClassTable,
    ) -> Result<(), BacnetEventError> {
        if self.schema_version != BACNET_EVENT_SCHEMA_VERSION {
            return Err(BacnetEventError::UnsupportedSchemaVersion);
        }
        notification_classes.validate()?;
        let mut names = BTreeSet::new();
        for (instance, descriptor) in &self.descriptors {
            descriptor.validate()?;
            if *instance != descriptor.id.instance || !names.insert(descriptor.object_name.as_str())
            {
                return Err(BacnetEventError::ObjectKeyOrNameMismatch);
            }
            if !notification_classes
                .descriptors
                .contains_key(&descriptor.notification_class.instance)
            {
                return Err(BacnetEventError::MissingNotificationClass);
            }
        }
        Ok(())
    }

    /// Notification classes cannot be deleted while Event Enrollment objects refer to them.
    pub fn ensure_notification_class_unused(&self, instance: u32) -> Result<(), BacnetEventError> {
        if self
            .descriptors
            .values()
            .any(|item| item.notification_class.instance == instance)
        {
            return Err(BacnetEventError::NotificationClassInUse);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetEventError {
    InvalidObjectIdentifier,
    InvalidDescriptor,
    InvalidRecipient,
    InvalidScheduleTime,
    InvalidTransitionIntent,
    InvalidTransitionMask,
    InvalidComponentBinding,
    DuplicateRecipient,
    TooManyRecipients,
    EventParameterMismatch,
    DuplicateObject,
    DuplicateObjectName,
    ObjectKeyOrNameMismatch,
    UnknownObject,
    MissingNotificationClass,
    NotificationClassInUse,
    DeliveryIdExhausted,
    EventNotificationOutboxFull,
    DeliveryAttemptExhausted,
    DeliveryLeaseExhausted,
    UnknownDelivery,
    DeliveryLeaseExpired,
    DeliveryAlreadyCompleted,
    StaleDeliveryLease,
    UnsupportedSchemaVersion,
    InvalidObservation,
    UnsupportedObservation,
}

/// Current Event_State maintained by the Station-owned BACnet event evaluator.
/// This is intentionally separate from Event_Enable: detection updates state
/// even when a particular transition is not configured for notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetEventState {
    #[default]
    Normal,
    Offnormal,
    Fault,
}

/// A transition accepted by the Station event evaluator. Transport delivery
/// and durable outbox settlement are deliberately handled by the runtime owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventTransitionIntent {
    pub enrollment_instance: u32,
    pub notification_class_instance: u32,
    pub state: BacnetEventState,
    pub transition: BacnetEventTransition,
    pub priority: u8,
    pub acknowledgement_required: bool,
    pub notify_type: BacnetNotifyType,
    pub observed_monotonic_ms: u64,
}

/// A single NotificationClass recipient delivery. This is serializable so the
/// Station owner can persist the queue in its event journal before dispatch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventNotificationDelivery {
    pub delivery_id: u64,
    pub intent: BacnetEventTransitionIntent,
    pub recipient: BacnetNotificationRecipient,
    pub attempt: u32,
    /// Fences completion calls from a Worker holding an expired lease.
    pub lease_generation: u64,
    pub lease_until_monotonic_ms: Option<u64>,
    /// Station scheduling gate after an explicit transport failure.
    /// Monotonic values are cleared during restart recovery.
    #[serde(default)]
    pub retry_after_monotonic_ms: Option<u64>,
    pub completed: bool,
}

/// Station-owned notification queue projection. A worker may claim a lease,
/// but only the authenticated Station owner may settle it. Serialize this
/// value as part of the Station event journal/snapshot; it is not an in-memory
/// transport queue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventNotificationOutbox {
    next_delivery_id: u64,
    deliveries: BTreeMap<u64, BacnetEventNotificationDelivery>,
}

impl BacnetEventNotificationOutbox {
    /// Maximum number of pending delivery records returned to a Station
    /// dispatcher in one page. Paging is stable because delivery IDs are
    /// monotonically increasing and terminal receipts are excluded.
    pub const MAX_DISPATCH_PAGE_SIZE: usize = 256;

    /// Read one delivery by its durable Station ID. The returned reference is
    /// read-only; lease settlement remains restricted to the outbox methods.
    pub fn delivery(&self, delivery_id: u64) -> Option<&BacnetEventNotificationDelivery> {
        self.deliveries.get(&delivery_id)
    }

    /// Return pending work after an exclusive delivery-ID cursor. This gives
    /// Station dispatchers a bounded restart-safe scan without exposing the
    /// internal map or handing Workers mutable queue ownership.
    pub fn pending_page(
        &self,
        after_delivery_id: Option<u64>,
        limit: usize,
    ) -> Result<Vec<BacnetEventNotificationDelivery>, BacnetEventError> {
        if limit == 0 || limit > Self::MAX_DISPATCH_PAGE_SIZE {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        let cursor = after_delivery_id.unwrap_or(0);
        Ok(self
            .deliveries
            .range((
                std::ops::Bound::Excluded(cursor),
                std::ops::Bound::Unbounded,
            ))
            .filter_map(|(_, item)| (!item.completed).then_some(item.clone()))
            .take(limit)
            .collect())
    }

    pub fn enqueue_transition(
        &mut self,
        intent: BacnetEventTransitionIntent,
        notification_class: &BacnetNotificationClassDescriptor,
        weekday_index: u8,
        minute_of_day: u16,
    ) -> Result<Vec<u64>, BacnetEventError> {
        self.enqueue_transition_at_time(
            intent,
            notification_class,
            weekday_index,
            minute_of_day,
            0,
            0,
        )
    }

    pub fn enqueue_transition_at_time(
        &mut self,
        intent: BacnetEventTransitionIntent,
        notification_class: &BacnetNotificationClassDescriptor,
        weekday_index: u8,
        minute_of_day: u16,
        second: u8,
        hundredths: u8,
    ) -> Result<Vec<u64>, BacnetEventError> {
        notification_class.validate()?;
        if intent.notification_class_instance != notification_class.id.instance {
            return Err(BacnetEventError::MissingNotificationClass);
        }
        if intent.enrollment_instance > BACNET_MAX_OBJECT_INSTANCE {
            return Err(BacnetEventError::InvalidTransitionIntent);
        }
        let state_matches_transition = matches!(
            (intent.state, intent.transition),
            (
                BacnetEventState::Offnormal,
                BacnetEventTransition::ToOffnormal
            ) | (BacnetEventState::Fault, BacnetEventTransition::ToFault)
                | (BacnetEventState::Normal, BacnetEventTransition::ToNormal)
        );
        if !(1..=16).contains(&intent.priority) || !state_matches_transition {
            return Err(BacnetEventError::InvalidTransitionIntent);
        }
        if intent.priority != notification_class.priority_for(intent.transition)
            || intent.acknowledgement_required
                != notification_class.acknowledgement_required_for(intent.transition)
        {
            return Err(BacnetEventError::InvalidTransitionIntent);
        }
        if weekday_index > 6 || minute_of_day > 1_439 || second > 59 || hundredths > 99 {
            return Err(BacnetEventError::InvalidScheduleTime);
        }
        let recipients = notification_class.recipients_for_transition_at_time(
            weekday_index,
            minute_of_day,
            second,
            hundredths,
            intent.transition,
        );
        // Reserve the entire ID range before mutating the outbox. A counter
        // overflow must never leave only some recipients queued for one alarm.
        let recipient_count =
            u64::try_from(recipients.len()).map_err(|_| BacnetEventError::DeliveryIdExhausted)?;
        let final_delivery_id = self
            .next_delivery_id
            .checked_add(recipient_count)
            .ok_or(BacnetEventError::DeliveryIdExhausted)?;
        let final_len = self
            .deliveries
            .len()
            .checked_add(recipients.len())
            .ok_or(BacnetEventError::EventNotificationOutboxFull)?;
        let prune_count = final_len.saturating_sub(MAX_EVENT_NOTIFICATION_DELIVERIES);
        // Keep the outbox bounded without discarding pending alarms. Only the
        // oldest completed receipts may be compacted; if pending work alone
        // fills the bound, reject the whole transition before mutating state.
        let completed_to_prune: Vec<u64> = self
            .deliveries
            .iter()
            .filter_map(|(id, item)| item.completed.then_some(*id))
            .take(prune_count)
            .collect();
        if completed_to_prune.len() != prune_count {
            return Err(BacnetEventError::EventNotificationOutboxFull);
        }
        let mut ids = Vec::with_capacity(recipients.len());
        for id in completed_to_prune {
            self.deliveries.remove(&id);
        }
        for (offset, recipient) in recipients.into_iter().enumerate() {
            let id = self.next_delivery_id + offset as u64 + 1;
            ids.push(id);
            self.deliveries.insert(
                id,
                BacnetEventNotificationDelivery {
                    delivery_id: id,
                    intent,
                    recipient: recipient.clone(),
                    attempt: 0,
                    lease_generation: 0,
                    lease_until_monotonic_ms: None,
                    retry_after_monotonic_ms: None,
                    completed: false,
                },
            );
        }
        self.next_delivery_id = final_delivery_id;
        Ok(ids)
    }

    /// Claim the oldest eligible delivery. Expired leases are reclaimed with
    /// an incremented attempt counter, allowing a replacement Worker to retry.
    pub fn claim_next(
        &mut self,
        now_monotonic_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<BacnetEventNotificationDelivery>, BacnetEventError> {
        if lease_ms == 0 || lease_ms > 60_000 {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        let Some(id) = self.deliveries.iter().find_map(|(id, item)| {
            (!item.completed
                && item
                    .lease_until_monotonic_ms
                    .is_none_or(|deadline| deadline <= now_monotonic_ms)
                && item
                    .retry_after_monotonic_ms
                    .is_none_or(|deadline| deadline <= now_monotonic_ms))
            .then_some(*id)
        }) else {
            return Ok(None);
        };
        let item = self
            .deliveries
            .get_mut(&id)
            .ok_or(BacnetEventError::UnknownDelivery)?;
        // Calculate every fallible counter/deadline before mutating the
        // delivery. A generation or clock overflow must not consume an
        // attempt while leaving the lease unissued.
        let next_attempt = item
            .attempt
            .checked_add(1)
            .ok_or(BacnetEventError::DeliveryAttemptExhausted)?;
        let next_lease_generation = item
            .lease_generation
            .checked_add(1)
            .ok_or(BacnetEventError::DeliveryAttemptExhausted)?;
        let lease_until = now_monotonic_ms
            .checked_add(lease_ms)
            .ok_or(BacnetEventError::DeliveryLeaseExhausted)?;
        item.attempt = next_attempt;
        item.lease_generation = next_lease_generation;
        item.lease_until_monotonic_ms = Some(lease_until);
        item.retry_after_monotonic_ms = None;
        Ok(Some(item.clone()))
    }

    pub fn complete(
        &mut self,
        delivery_id: u64,
        lease_generation: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), BacnetEventError> {
        let item = self
            .deliveries
            .get_mut(&delivery_id)
            .ok_or(BacnetEventError::UnknownDelivery)?;
        if item.lease_generation != lease_generation {
            return Err(BacnetEventError::StaleDeliveryLease);
        }
        if item.completed {
            return Ok(());
        }
        if item
            .lease_until_monotonic_ms
            .is_none_or(|deadline| deadline <= now_monotonic_ms)
        {
            return Err(BacnetEventError::DeliveryLeaseExpired);
        }
        item.completed = true;
        item.lease_until_monotonic_ms = None;
        item.retry_after_monotonic_ms = None;
        Ok(())
    }

    pub fn fail(
        &mut self,
        delivery_id: u64,
        lease_generation: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), BacnetEventError> {
        let item = self
            .deliveries
            .get_mut(&delivery_id)
            .ok_or(BacnetEventError::UnknownDelivery)?;
        if item.lease_generation != lease_generation {
            return Err(BacnetEventError::StaleDeliveryLease);
        }
        if item.completed {
            return Ok(());
        }
        if item
            .lease_until_monotonic_ms
            .is_none_or(|deadline| deadline <= now_monotonic_ms)
        {
            return Err(BacnetEventError::DeliveryLeaseExpired);
        }
        item.lease_until_monotonic_ms = None;
        Ok(())
    }

    /// Record a transport failure and defer the next claim with bounded
    /// exponential backoff (1, 2, 4 ... 60 seconds). The caller must pass the
    /// current lease generation; stale Workers cannot schedule retries.
    pub fn fail_with_backoff(
        &mut self,
        delivery_id: u64,
        lease_generation: u64,
        now_monotonic_ms: u64,
    ) -> Result<u64, BacnetEventError> {
        let item = self
            .deliveries
            .get_mut(&delivery_id)
            .ok_or(BacnetEventError::UnknownDelivery)?;
        if item.lease_generation != lease_generation {
            return Err(BacnetEventError::StaleDeliveryLease);
        }
        if item.completed {
            return Err(BacnetEventError::DeliveryAlreadyCompleted);
        }
        if item
            .lease_until_monotonic_ms
            .is_none_or(|deadline| deadline <= now_monotonic_ms)
        {
            return Err(BacnetEventError::DeliveryLeaseExpired);
        }
        let exponent = item.attempt.saturating_sub(1).min(6);
        let delay_ms = 1_000u64.checked_shl(exponent).unwrap_or(60_000).min(60_000);
        let retry_at = now_monotonic_ms
            .checked_add(delay_ms)
            .ok_or(BacnetEventError::DeliveryLeaseExhausted)?;
        item.lease_until_monotonic_ms = None;
        item.retry_after_monotonic_ms = Some(retry_at);
        Ok(retry_at)
    }

    /// Clear process-local monotonic leases during Station recovery. The
    /// durable delivery records remain pending and are eligible for a new
    /// authenticated Worker claim after restart.
    pub fn recover_after_restart(&mut self) {
        for item in self.deliveries.values_mut() {
            if !item.completed {
                item.lease_until_monotonic_ms = None;
                item.retry_after_monotonic_ms = None;
            }
        }
    }
    pub fn pending_len(&self) -> usize {
        self.deliveries
            .values()
            .filter(|item| !item.completed)
            .count()
    }

    pub fn validate(&self) -> Result<(), BacnetEventError> {
        if self.deliveries.len() > MAX_EVENT_NOTIFICATION_DELIVERIES
            || self.deliveries.iter().any(|(id, item)| {
            *id == 0
                || *id != item.delivery_id
                || item.intent.enrollment_instance > BACNET_MAX_OBJECT_INSTANCE
                || item.intent.notification_class_instance > BACNET_MAX_OBJECT_INSTANCE
                || item.attempt == 0 && (item.lease_generation != 0 || item.lease_until_monotonic_ms.is_some())
                || u64::from(item.attempt) != item.lease_generation
                || item.recipient.validate().is_err()
                || !(1..=16).contains(&item.intent.priority)
                || !matches!(
                    (item.intent.state, item.intent.transition),
                    (BacnetEventState::Offnormal, BacnetEventTransition::ToOffnormal)
                        | (BacnetEventState::Fault, BacnetEventTransition::ToFault)
                        | (BacnetEventState::Normal, BacnetEventTransition::ToNormal)
                )
                // A completed delivery must never retain an active lease.
                || item.completed && (item.lease_until_monotonic_ms.is_some() || item.retry_after_monotonic_ms.is_some())
                || item.lease_until_monotonic_ms.is_some() && item.retry_after_monotonic_ms.is_some()
        }) {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        if self.next_delivery_id < self.deliveries.keys().next_back().copied().unwrap_or(0) {
            return Err(BacnetEventError::InvalidDescriptor);
        }
        Ok(())
    }
}

/// Typed value snapshot supplied by the Station Point Runtime to the
/// Niagara EventEnrollment evaluator. No protocol parsing occurs in this
/// layer; the BACnet worker has already decoded the property value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BacnetEventObservedValue {
    Boolean(bool),
    Real(f64),
    Unsigned(u64),
    Signed(i64),
    Enumerated(u32),
    Text(String),
    /// CharacterString with the BACnet encoding selector preserved.
    TextWithEncoding {
        encoding: u8,
        bytes: Vec<u8>,
    },
    BitString(BacnetEventBitStringValue),
    Null,
}

/// One coherent Point Runtime observation. previous_value is required for
/// ChangeOfValue; reliability_fault drives Event_State=Fault independently
/// from the event's normal/offnormal criterion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventObservation {
    pub value: BacnetEventObservedValue,
    pub previous_value: Option<BacnetEventObservedValue>,
    pub reliability_fault: bool,
    /// BACnet Status_Flags bitstring in order in_alarm, fault, overridden,
    /// out_of_service (least-significant bit is in_alarm).
    pub status_flags: u8,
    /// Values of secondary BACnet references resolved by Station Point
    /// Runtime. Keys are produced by station_snapshot_key().
    #[serde(default)]
    pub referenced_values: BTreeMap<String, BacnetEventObservedValue>,
    /// Effective command target for CommandFailure evaluation.
    #[serde(default)]
    pub commanded_value: Option<BacnetEventObservedValue>,
    /// Current Log_Buffer record count for BufferReady evaluation.
    #[serde(default)]
    pub buffer_record_count: Option<u32>,
}

impl BacnetEventEnrollmentDescriptor {
    /// Evaluate the supported Niagara Event_Parameter choices against one
    /// Station-owned point snapshot. Choices requiring a second remote
    /// property reference or a specialized protocol datum return an error;
    /// they are never silently approximated.
    pub fn evaluate_observation(
        &self,
        observation: &BacnetEventObservation,
        current_state: BacnetEventState,
    ) -> Result<BacnetEventState, BacnetEventError> {
        self.validate()?;
        if observation.reliability_fault {
            return Ok(BacnetEventState::Fault);
        }
        let offnormal = match &self.event_parameters {
            BacnetEventParameters::CommandFailure {
                feedback_property_reference,
                ..
            } => {
                let feedback = observation
                    .referenced_values
                    .get(&feedback_property_reference.station_snapshot_key())
                    .ok_or(BacnetEventError::InvalidObservation)?;
                let commanded = observation
                    .commanded_value
                    .as_ref()
                    .ok_or(BacnetEventError::InvalidObservation)?;
                feedback != commanded
            }
            BacnetEventParameters::ChangeOfLifeSafety {
                list_of_life_safety_alarm_values,
                list_of_alarm_values,
                mode_property_reference,
                ..
            } => {
                let state = observed_unsigned(&observation.value)?;
                let mode = observation
                    .referenced_values
                    .get(&mode_property_reference.station_snapshot_key())
                    .ok_or(BacnetEventError::InvalidObservation)?;
                let mode = observed_unsigned(mode)?;
                let state =
                    u32::try_from(state).map_err(|_| BacnetEventError::InvalidObservation)?;
                let mode = u32::try_from(mode).map_err(|_| BacnetEventError::InvalidObservation)?;
                list_of_life_safety_alarm_values.contains(&state)
                    && list_of_alarm_values.contains(&mode)
            }
            BacnetEventParameters::BufferReady {
                notification_threshold,
                previous_notification_count,
            } => {
                let count = observation
                    .buffer_record_count
                    .ok_or(BacnetEventError::InvalidObservation)?;
                count.wrapping_sub(*previous_notification_count) >= *notification_threshold
            }
            BacnetEventParameters::FloatingLimitSetpoint {
                setpoint_reference,
                low_diff_limit,
                high_diff_limit,
                deadband,
                ..
            } => {
                let current = observed_numeric(&observation.value)?;
                let setpoint = observation
                    .referenced_values
                    .get(&setpoint_reference.station_snapshot_key())
                    .ok_or(BacnetEventError::InvalidObservation)?;
                let delta = current - observed_numeric(setpoint)?;
                if current_state == BacnetEventState::Offnormal {
                    delta < -*low_diff_limit + *deadband || delta > *high_diff_limit - *deadband
                } else {
                    delta < -*low_diff_limit || delta > *high_diff_limit
                }
            }
            BacnetEventParameters::UnsignedRange {
                low_limit,
                high_limit,
                ..
            } => {
                let value = observed_unsigned(&observation.value)?;
                value < u64::from(*low_limit) || value > u64::from(*high_limit)
            }
            BacnetEventParameters::ChangeOfValue { increment, .. } => {
                let current = observed_numeric(&observation.value)?;
                let previous = observed_numeric(
                    observation
                        .previous_value
                        .as_ref()
                        .ok_or(BacnetEventError::InvalidObservation)?,
                )?;
                (current - previous).abs() >= *increment
            }
            BacnetEventParameters::OutOfRange {
                low_limit,
                high_limit,
                deadband,
                ..
            } => {
                let value = observed_numeric(&observation.value)?;
                if current_state == BacnetEventState::Offnormal {
                    value < low_limit + deadband || value > high_limit - deadband
                } else {
                    value < *low_limit || value > *high_limit
                }
            }
            BacnetEventParameters::ChangeOfState {
                monitored_states,
                property_states,
                ..
            } => match &observation.value {
                BacnetEventObservedValue::Boolean(value) => property_states
                    .iter()
                    .any(|state| state.value == BacnetEventPropertyStateValue::Boolean(*value)),
                BacnetEventObservedValue::Unsigned(value) => {
                    property_states
                        .iter()
                        .any(|state| state.value == BacnetEventPropertyStateValue::Unsigned(*value))
                        || u32::try_from(*value)
                            .ok()
                            .is_some_and(|value| monitored_states.contains(&value))
                }
                BacnetEventObservedValue::Enumerated(value) => {
                    property_states.iter().any(|state| {
                        state.value == BacnetEventPropertyStateValue::Enumerated(*value)
                    }) || monitored_states.contains(value)
                }
                _ => return Err(BacnetEventError::InvalidObservation),
            },
            BacnetEventParameters::ChangeOfCharacterString { alarm_values, .. } => {
                match &observation.value {
                    BacnetEventObservedValue::Text(value) => alarm_values.iter().any(|candidate| {
                        candidate.encoding == 0 && candidate.bytes == value.as_bytes()
                    }),
                    BacnetEventObservedValue::TextWithEncoding { encoding, bytes } => {
                        alarm_values.iter().any(|candidate| {
                            candidate.encoding == *encoding && candidate.bytes == *bytes
                        })
                    }
                    _ => return Err(BacnetEventError::InvalidObservation),
                }
            }
            BacnetEventParameters::ChangeOfStatusFlags { selected_flags, .. } => {
                // BACnet BitString bits are MSB-first on the wire. The
                // Station snapshot stores Status_Flags as low-order bits
                // (in_alarm=bit 0 through out_of_service=bit 3).
                let selected = selected_flags.bytes.first().copied().unwrap_or(0) >> 4;
                observation.status_flags & selected != 0
            }
            BacnetEventParameters::ChangeOfBitstring {
                bitmask_unused_bits,
                bitmask,
                list_of_bitstring_values,
                ..
            } => {
                let BacnetEventObservedValue::BitString(value) = &observation.value else {
                    return Err(BacnetEventError::InvalidObservation);
                };
                let width = bitmask.len().max(value.bytes.len());
                let masked: Vec<u8> = (0..width)
                    .map(|index| {
                        let source = value.bytes.get(index).copied().unwrap_or(0);
                        let mask = bitmask.get(index).copied().unwrap_or(0);
                        source & mask
                    })
                    .collect();
                list_of_bitstring_values.iter().any(|candidate| {
                    candidate.unused_bits == *bitmask_unused_bits && candidate.bytes == masked
                })
            }
            BacnetEventParameters::ChangeOfValueBitmask {
                unused_bits,
                bitmask,
                ..
            } => {
                let BacnetEventObservedValue::BitString(value) = &observation.value else {
                    return Err(BacnetEventError::InvalidObservation);
                };
                let BacnetEventObservedValue::BitString(previous) = observation
                    .previous_value
                    .as_ref()
                    .ok_or(BacnetEventError::InvalidObservation)?
                else {
                    return Err(BacnetEventError::InvalidObservation);
                };
                if value.unused_bits != *unused_bits || previous.unused_bits != *unused_bits {
                    return Err(BacnetEventError::InvalidObservation);
                }
                let width = bitmask
                    .len()
                    .max(value.bytes.len())
                    .max(previous.bytes.len());
                (0..width).any(|index| {
                    let mask = bitmask.get(index).copied().unwrap_or(0);
                    let current = value.bytes.get(index).copied().unwrap_or(0);
                    let prior = previous.bytes.get(index).copied().unwrap_or(0);
                    ((current ^ prior) & mask) != 0
                })
            }
            _ => return Err(BacnetEventError::UnsupportedObservation),
        };
        Ok(if offnormal {
            BacnetEventState::Offnormal
        } else {
            BacnetEventState::Normal
        })
    }
}

fn observed_numeric(value: &BacnetEventObservedValue) -> Result<f64, BacnetEventError> {
    let numeric = match value {
        BacnetEventObservedValue::Real(value) => *value,
        BacnetEventObservedValue::Unsigned(value) => *value as f64,
        BacnetEventObservedValue::Signed(value) => *value as f64,
        BacnetEventObservedValue::Enumerated(value) => f64::from(*value),
        _ => return Err(BacnetEventError::InvalidObservation),
    };
    if numeric.is_finite() {
        Ok(numeric)
    } else {
        Err(BacnetEventError::InvalidObservation)
    }
}

fn observed_unsigned(value: &BacnetEventObservedValue) -> Result<u64, BacnetEventError> {
    match value {
        BacnetEventObservedValue::Unsigned(value) => Ok(*value),
        BacnetEventObservedValue::Enumerated(value) => Ok(u64::from(*value)),
        _ => Err(BacnetEventError::InvalidObservation),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingBacnetEventTransition {
    state: BacnetEventState,
    since_monotonic_ms: u64,
}

/// Deterministic Niagara EventEnrollment transition kernel. It consumes a
/// condition already evaluated by the Station Point Runtime; it never reads
/// the network or dispatches notifications itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetEventRuntimeState {
    states: BTreeMap<u32, BacnetEventState>,
    pending: BTreeMap<u32, PendingBacnetEventTransition>,
}

impl BacnetEventRuntimeState {
    /// Discard delay candidates after Station restart. Their monotonic
    /// timestamps belong to the previous boot and must never be compared with
    /// the new process clock; committed Event_State values remain authoritative.
    pub fn recover_after_restart(&mut self) {
        self.pending.clear();
    }

    pub fn state(&self, enrollment_instance: u32) -> BacnetEventState {
        self.states
            .get(&enrollment_instance)
            .copied()
            .unwrap_or_default()
    }

    /// End-to-end Station-side observation path: evaluate the Niagara
    /// condition from a typed point snapshot, apply Event_Detection_Enable and
    /// timeDelay, then produce a transition intent only when Event_Enable and
    /// NotificationClass policy permit it.
    pub fn observe_point(
        &mut self,
        enrollment: &BacnetEventEnrollmentDescriptor,
        notification_classes: &BacnetNotificationClassTable,
        observation: &BacnetEventObservation,
        now_monotonic_ms: u64,
    ) -> Result<Option<BacnetEventTransitionIntent>, BacnetEventError> {
        let desired =
            enrollment.evaluate_observation(observation, self.state(enrollment.id.instance))?;
        self.observe(enrollment, notification_classes, desired, now_monotonic_ms)
    }

    pub fn observe(
        &mut self,
        enrollment: &BacnetEventEnrollmentDescriptor,
        notification_classes: &BacnetNotificationClassTable,
        desired_state: BacnetEventState,
        now_monotonic_ms: u64,
    ) -> Result<Option<BacnetEventTransitionIntent>, BacnetEventError> {
        enrollment.validate()?;
        if !enrollment.detection_enabled() {
            self.pending.remove(&enrollment.id.instance);
            return Ok(None);
        }

        let current = self.state(enrollment.id.instance);
        if desired_state == current {
            self.pending.remove(&enrollment.id.instance);
            return Ok(None);
        }

        let pending_since = match self.pending.get(&enrollment.id.instance) {
            Some(pending) if pending.state == desired_state => pending.since_monotonic_ms,
            _ => now_monotonic_ms,
        };

        let delay_seconds = enrollment.event_parameters.time_delay_seconds();
        let delay_ms = u64::from(delay_seconds).saturating_mul(1_000);
        if now_monotonic_ms.saturating_sub(pending_since) < delay_ms {
            self.pending.insert(
                enrollment.id.instance,
                PendingBacnetEventTransition {
                    state: desired_state,
                    since_monotonic_ms: pending_since,
                },
            );
            return Ok(None);
        }

        let transition = match desired_state {
            BacnetEventState::Normal => BacnetEventTransition::ToNormal,
            BacnetEventState::Offnormal => BacnetEventTransition::ToOffnormal,
            BacnetEventState::Fault => BacnetEventTransition::ToFault,
        };

        // Resolve every dependency before committing Event_State. A broken
        // NotificationClass must not consume the pending transition and lose
        // the alarm on the next Point Runtime observation.
        let intent = if enrollment.notification_enabled_for(transition) {
            let notification_class = notification_classes
                .descriptors
                .get(&enrollment.notification_class.instance)
                .ok_or(BacnetEventError::MissingNotificationClass)?;
            notification_class.validate()?;
            Some(BacnetEventTransitionIntent {
                enrollment_instance: enrollment.id.instance,
                notification_class_instance: notification_class.id.instance,
                state: desired_state,
                transition,
                priority: notification_class.priority_for(transition),
                acknowledgement_required: notification_class
                    .acknowledgement_required_for(transition),
                notify_type: enrollment.notify_type,
                observed_monotonic_ms: now_monotonic_ms,
            })
        } else {
            None
        };

        self.pending.remove(&enrollment.id.instance);
        self.states.insert(enrollment.id.instance, desired_state);
        Ok(intent)
    }
}

impl BacnetEventParameters {
    /// Niagara Event_Parameter timeDelay, in seconds. Choices without a
    /// timeDelay field (including BufferReady) are immediate.
    pub const fn time_delay_seconds(&self) -> u32 {
        match self {
            Self::ChangeOfBitstring {
                time_delay_seconds, ..
            }
            | Self::CommandFailure {
                time_delay_seconds, ..
            }
            | Self::UnsignedRange {
                time_delay_seconds, ..
            }
            | Self::ChangeOfLifeSafety {
                time_delay_seconds, ..
            }
            | Self::ChangeOfValue {
                time_delay_seconds, ..
            }
            | Self::ChangeOfCharacterString {
                time_delay_seconds, ..
            }
            | Self::ChangeOfStatusFlags {
                time_delay_seconds, ..
            }
            | Self::ChangeOfValueBitmask {
                time_delay_seconds, ..
            }
            | Self::ChangeOfState {
                time_delay_seconds, ..
            }
            | Self::OutOfRange {
                time_delay_seconds, ..
            }
            | Self::FloatingLimitSetpoint {
                time_delay_seconds, ..
            } => *time_delay_seconds,
            Self::None | Self::BufferReady { .. } | Self::FloatingLimit { .. } => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(id: &str) -> BacnetServerComponentBinding {
        BacnetServerComponentBinding {
            station_id: "station".into(),
            component_id: id.into(),
            generation: 1,
        }
    }

    fn notification_class(instance: u32) -> BacnetNotificationClassDescriptor {
        BacnetNotificationClassDescriptor {
            id: BacnetObjectId {
                object_type: 15,
                instance,
            },
            object_name: format!("class-{instance}"),
            description: String::new(),
            component: binding("notify"),
            priorities: [1, 2, 3],
            ack_required_mask: BacnetEventTransition::ToOffnormal.mask(),
            recipients: vec![BacnetNotificationRecipient {
                device_instance: 100,
                process_identifier: 7,
                valid_days_mask: 0x7f,
                from_minutes: 0,
                from_seconds: 0,
                from_hundredths: 0,
                to_minutes: 1_439,
                to_seconds: 59,
                to_hundredths: 99,
                transitions_mask: 0x07,
                issue_confirmed_notifications: true,
            }],
            folder_id: None,
            revision: 1,
        }
    }

    fn enrollment(instance: u32, class_instance: u32) -> BacnetEventEnrollmentDescriptor {
        BacnetEventEnrollmentDescriptor {
            id: BacnetObjectId {
                object_type: 9,
                instance,
            },
            object_name: format!("event-{instance}"),
            description: String::new(),
            component: binding("event"),
            monitored_object: BacnetObjectId {
                object_type: 0,
                instance: 12,
            },
            monitored_property: BacnetEventPropertyReference {
                property_identifier: 85,
                array_index: None,
            },
            event_type: BacnetEventType::ChangeOfValue,
            event_parameters: BacnetEventParameters::ChangeOfValue {
                time_delay_seconds: 0,
                increment: 0.5,
            },
            notification_class: BacnetObjectId {
                object_type: 15,
                instance: class_instance,
            },
            notify_type: BacnetNotifyType::Alarm,
            event_detection_enable: true,
            event_enable_mask: 0x07,
            folder_id: None,
            revision: 1,
        }
    }

    #[test]
    fn event_enrollment_rejects_invalid_notification_class_table() {
        let classes = BacnetNotificationClassTable {
            schema_version: BACNET_EVENT_SCHEMA_VERSION + 1,
            ..BacnetNotificationClassTable::default()
        };
        let mut events = BacnetEventEnrollmentTable::default();

        assert_eq!(
            events.insert(enrollment(12, 3), &classes),
            Err(BacnetEventError::UnsupportedSchemaVersion)
        );
        assert_eq!(
            events.validate(&classes),
            Err(BacnetEventError::UnsupportedSchemaVersion)
        );
    }

    #[test]
    fn legacy_event_parameter_snapshots_default_missing_time_delay_to_zero() {
        let cov: BacnetEventParameters =
            serde_json::from_str(r#"{"kind":"change_of_value","increment":0.5}"#).unwrap();
        assert_eq!(
            cov,
            BacnetEventParameters::ChangeOfValue {
                time_delay_seconds: 0,
                increment: 0.5,
            }
        );
        let out_of_range: BacnetEventParameters = serde_json::from_str(
            r#"{"kind":"out_of_range","low_limit":1.0,"high_limit":9.0,"deadband":0.5}"#,
        )
        .unwrap();
        assert_eq!(
            out_of_range,
            BacnetEventParameters::OutOfRange {
                time_delay_seconds: 0,
                low_limit: 1.0,
                high_limit: 9.0,
                deadband: 0.5,
            }
        );
    }

    #[test]
    fn floating_limit_reference_preserves_niagara_device_object_property_reference() {
        let parameters = BacnetEventParameters::FloatingLimitSetpoint {
            time_delay_seconds: 5,
            setpoint_reference: BacnetEventDeviceObjectPropertyReference {
                object: BacnetObjectId {
                    object_type: 0,
                    instance: 12,
                },
                property_identifier: 85,
                array_index: Some(3),
                device_instance: Some(123),
            },
            low_diff_limit: 1.0,
            high_diff_limit: 2.0,
            deadband: 0.25,
        };
        assert_eq!(
            parameters.validate_for(BacnetEventType::FloatingLimit),
            Ok(())
        );
        let encoded = serde_json::to_string(&parameters).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetEventParameters>(&encoded).unwrap(),
            parameters
        );

        let mut invalid = parameters.clone();
        if let BacnetEventParameters::FloatingLimitSetpoint {
            setpoint_reference, ..
        } = &mut invalid
        {
            setpoint_reference.property_identifier = BACNET_MAX_PROPERTY_IDENTIFIER + 1;
        }
        assert_eq!(
            invalid.validate_for(BacnetEventType::FloatingLimit),
            Err(BacnetEventError::EventParameterMismatch)
        );
    }

    #[test]
    fn change_of_life_safety_preserves_state_enumerations_and_reference() {
        let parameters = BacnetEventParameters::ChangeOfLifeSafety {
            time_delay_seconds: 6,
            list_of_life_safety_alarm_values: vec![2, 5],
            list_of_alarm_values: vec![0, 7],
            mode_property_reference: BacnetEventDeviceObjectPropertyReference {
                object: BacnetObjectId {
                    object_type: 0,
                    instance: 7,
                },
                property_identifier: 81,
                array_index: Some(1),
                device_instance: Some(1001),
            },
        };
        assert_eq!(
            parameters.validate_for(BacnetEventType::ChangeOfLifeSafety),
            Ok(())
        );
        let encoded = serde_json::to_string(&parameters).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetEventParameters>(&encoded).unwrap(),
            parameters
        );

        let mut invalid = parameters.clone();
        if let BacnetEventParameters::ChangeOfLifeSafety {
            mode_property_reference,
            ..
        } = &mut invalid
        {
            mode_property_reference.property_identifier = BACNET_MAX_PROPERTY_IDENTIFIER + 1;
        }
        assert_eq!(
            invalid.validate_for(BacnetEventType::ChangeOfLifeSafety),
            Err(BacnetEventError::EventParameterMismatch)
        );
    }

    #[test]
    fn unsupported_access_event_cannot_pass_with_empty_parameters() {
        assert_eq!(
            BacnetEventParameters::None.validate_for(BacnetEventType::AccessEvent),
            Err(BacnetEventError::EventParameterMismatch)
        );
    }

    #[test]
    fn buffer_ready_and_unsigned_range_parameters_validate_and_round_trip() {
        let buffer_ready = BacnetEventParameters::BufferReady {
            notification_threshold: 32,
            previous_notification_count: 7,
        };
        assert_eq!(
            buffer_ready.validate_for(BacnetEventType::BufferReady),
            Ok(())
        );
        assert_eq!(
            serde_json::from_str::<BacnetEventParameters>(
                &serde_json::to_string(&buffer_ready).unwrap()
            )
            .unwrap(),
            buffer_ready
        );

        let unsigned_range = BacnetEventParameters::UnsignedRange {
            time_delay_seconds: 4,
            low_limit: 256,
            high_limit: 512,
        };
        assert_eq!(
            unsigned_range.validate_for(BacnetEventType::UnsignedRange),
            Ok(())
        );
        let invalid = BacnetEventParameters::UnsignedRange {
            time_delay_seconds: 4,
            low_limit: 513,
            high_limit: 512,
        };
        assert_eq!(
            invalid.validate_for(BacnetEventType::UnsignedRange),
            Err(BacnetEventError::EventParameterMismatch)
        );
    }

    #[test]
    fn character_string_and_status_flags_parameters_validate_losslessly() {
        let character_strings = BacnetEventParameters::ChangeOfCharacterString {
            time_delay_seconds: 9,
            alarm_values: vec![
                BacnetEventCharacterStringValue {
                    encoding: 0,
                    bytes: b"ALARM".to_vec(),
                },
                BacnetEventCharacterStringValue {
                    encoding: 5,
                    bytes: vec![0xc2, 0xb0],
                },
            ],
        };
        assert_eq!(
            character_strings.validate_for(BacnetEventType::ChangeOfCharacterString),
            Ok(())
        );
        let encoded = serde_json::to_string(&character_strings).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetEventParameters>(&encoded).unwrap(),
            character_strings
        );

        let status_flags = BacnetEventParameters::ChangeOfStatusFlags {
            time_delay_seconds: 7,
            selected_flags: BacnetEventBitStringValue {
                unused_bits: 4,
                bytes: vec![0xa0],
            },
        };
        assert_eq!(
            status_flags.validate_for(BacnetEventType::ChangeOfStatusFlags),
            Ok(())
        );
        let invalid = BacnetEventParameters::ChangeOfStatusFlags {
            time_delay_seconds: 0,
            selected_flags: BacnetEventBitStringValue {
                unused_bits: 3,
                bytes: vec![0xa0],
            },
        };
        assert_eq!(
            invalid.validate_for(BacnetEventType::ChangeOfStatusFlags),
            Err(BacnetEventError::EventParameterMismatch)
        );
    }

    #[test]
    fn change_of_bitstring_preserves_bit_lengths_and_round_trips() {
        let parameters = BacnetEventParameters::ChangeOfBitstring {
            time_delay_seconds: 12,
            bitmask_unused_bits: 3,
            bitmask: vec![0xa0],
            list_of_bitstring_values: vec![
                BacnetEventBitStringValue {
                    unused_bits: 2,
                    bytes: vec![0xc0],
                },
                BacnetEventBitStringValue {
                    unused_bits: 0,
                    bytes: vec![0x55],
                },
            ],
        };
        assert_eq!(
            parameters.validate_for(BacnetEventType::ChangeOfBitstring),
            Ok(())
        );
        let encoded = serde_json::to_string(&parameters).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetEventParameters>(&encoded).unwrap(),
            parameters
        );

        let invalid = BacnetEventParameters::ChangeOfBitstring {
            time_delay_seconds: 0,
            bitmask_unused_bits: 2,
            bitmask: vec![0xa3],
            list_of_bitstring_values: vec![BacnetEventBitStringValue {
                unused_bits: 0,
                bytes: vec![0x01],
            }],
        };
        assert_eq!(
            invalid.validate_for(BacnetEventType::ChangeOfBitstring),
            Err(BacnetEventError::EventParameterMismatch)
        );
    }

    #[test]
    fn cov_bitmask_criteria_preserve_bacnet_unused_bit_semantics() {
        let valid = BacnetEventParameters::ChangeOfValueBitmask {
            time_delay_seconds: 3,
            unused_bits: 3,
            bitmask: vec![0xa0],
        };
        assert_eq!(valid.validate_for(BacnetEventType::ChangeOfValue), Ok(()));
        let empty = BacnetEventParameters::ChangeOfValueBitmask {
            time_delay_seconds: 0,
            unused_bits: 0,
            bitmask: Vec::new(),
        };
        assert_eq!(empty.validate_for(BacnetEventType::ChangeOfValue), Ok(()));

        for invalid in [
            BacnetEventParameters::ChangeOfValueBitmask {
                time_delay_seconds: 0,
                unused_bits: 8,
                bitmask: vec![0],
            },
            BacnetEventParameters::ChangeOfValueBitmask {
                time_delay_seconds: 0,
                unused_bits: 3,
                bitmask: vec![0xa7],
            },
        ] {
            assert_eq!(
                invalid.validate_for(BacnetEventType::ChangeOfValue),
                Err(BacnetEventError::EventParameterMismatch)
            );
        }
    }

    #[test]
    fn change_of_state_preserves_property_state_choice_and_legacy_snapshots() {
        let legacy: BacnetEventParameters =
            serde_json::from_str(r#"{"kind":"change_of_state","monitored_states":[1,2]}"#).unwrap();
        assert_eq!(
            legacy,
            BacnetEventParameters::ChangeOfState {
                time_delay_seconds: 0,
                monitored_states: vec![1, 2],
                property_states: Vec::new(),
            }
        );
        let typed = BacnetEventParameters::ChangeOfState {
            time_delay_seconds: 12,
            monitored_states: Vec::new(),
            property_states: vec![
                BacnetEventPropertyState {
                    choice: 1,
                    value: BacnetEventPropertyStateValue::Enumerated(0),
                },
                BacnetEventPropertyState {
                    choice: 1,
                    value: BacnetEventPropertyStateValue::Enumerated(1),
                },
                BacnetEventPropertyState {
                    choice: 11,
                    value: BacnetEventPropertyStateValue::Unsigned(7),
                },
                BacnetEventPropertyState {
                    choice: 0,
                    value: BacnetEventPropertyStateValue::Boolean(true),
                },
            ],
        };
        assert_eq!(typed.validate_for(BacnetEventType::ChangeOfState), Ok(()));
        let encoded = serde_json::to_string(&typed).unwrap();
        assert_eq!(
            serde_json::from_str::<BacnetEventParameters>(&encoded).unwrap(),
            typed
        );

        let duplicate = BacnetEventParameters::ChangeOfState {
            time_delay_seconds: 0,
            monitored_states: Vec::new(),
            property_states: vec![
                BacnetEventPropertyState {
                    choice: 1,
                    value: BacnetEventPropertyStateValue::Enumerated(1),
                },
                BacnetEventPropertyState {
                    choice: 1,
                    value: BacnetEventPropertyStateValue::Enumerated(1),
                },
            ],
        };
        assert_eq!(
            duplicate.validate_for(BacnetEventType::ChangeOfState),
            Err(BacnetEventError::EventParameterMismatch)
        );
    }

    #[test]
    fn notification_class_preserves_priority_ack_and_recipient_policy() {
        let descriptor = notification_class(3);
        assert_eq!(descriptor.descriptor_slot_name(), "notificationClass_3");
        assert_eq!(descriptor.validate(), Ok(()));
        assert_eq!(descriptor.priorities, [1, 2, 3]);
        assert!(descriptor.recipients[0].issue_confirmed_notifications);
    }

    #[test]
    fn event_enrollment_keeps_detection_and_notification_gates_independent() {
        let mut descriptor = enrollment(12, 3);
        descriptor.event_detection_enable = false;
        descriptor.event_enable_mask = BacnetEventTransition::ToFault.mask();

        assert!(!descriptor.detection_enabled());
        assert!(!descriptor.notification_enabled_for(BacnetEventTransition::ToOffnormal));
        assert!(descriptor.notification_enabled_for(BacnetEventTransition::ToFault));
        assert!(!descriptor.notification_enabled_for(BacnetEventTransition::ToNormal));

        descriptor.event_detection_enable = true;
        assert!(descriptor.detection_enabled());
        // Enabling detection does not implicitly enable every notification.
        assert!(!descriptor.notification_enabled_for(BacnetEventTransition::ToOffnormal));
        assert!(descriptor.notification_enabled_for(BacnetEventTransition::ToFault));
    }

    #[test]
    fn notification_class_resolves_transition_priority_ack_and_recipient_policy() {
        let mut descriptor = notification_class(3);
        descriptor.priorities = [4, 9, 15];
        descriptor.ack_required_mask =
            BacnetEventTransition::ToOffnormal.mask() | BacnetEventTransition::ToNormal.mask();
        let mut normal_only = descriptor.recipients[0].clone();
        normal_only.process_identifier = 8;
        normal_only.transitions_mask = BacnetEventTransition::ToNormal.mask();
        descriptor.recipients.push(normal_only);

        assert_eq!(
            descriptor.priority_for(BacnetEventTransition::ToOffnormal),
            4
        );
        assert_eq!(descriptor.priority_for(BacnetEventTransition::ToFault), 9);
        assert_eq!(descriptor.priority_for(BacnetEventTransition::ToNormal), 15);
        assert!(descriptor.acknowledgement_required_for(BacnetEventTransition::ToOffnormal));
        assert!(!descriptor.acknowledgement_required_for(BacnetEventTransition::ToFault));
        assert!(descriptor.acknowledgement_required_for(BacnetEventTransition::ToNormal));

        let recipients =
            descriptor.recipients_for_transition_at(0, 12 * 60, BacnetEventTransition::ToOffnormal);
        assert_eq!(recipients.len(), 1);
        assert_eq!(recipients[0].process_identifier, 7);
        assert!(recipients[0].issue_confirmed_notifications);

        let normal_recipients =
            descriptor.recipients_for_transition_at(0, 12 * 60, BacnetEventTransition::ToNormal);
        assert_eq!(normal_recipients.len(), 2);
    }

    #[test]
    fn notification_class_priorities_must_be_bacnet_command_priorities() {
        let mut descriptor = notification_class(1);
        descriptor.priorities = [1, 16, 8];
        assert_eq!(descriptor.validate(), Ok(()));

        descriptor.priorities = [0, 2, 3];
        assert_eq!(
            descriptor.validate(),
            Err(BacnetEventError::InvalidDescriptor)
        );

        descriptor.priorities = [1, 17, 3];
        assert_eq!(
            descriptor.validate(),
            Err(BacnetEventError::InvalidDescriptor)
        );
    }

    #[test]
    fn notification_class_rejects_duplicate_or_invalid_recipients() {
        let mut descriptor = notification_class(1);
        descriptor.recipients.push(descriptor.recipients[0].clone());
        assert_eq!(
            descriptor.validate(),
            Err(BacnetEventError::DuplicateRecipient)
        );
        descriptor.recipients.pop();
        descriptor.recipients[0].valid_days_mask = 0x80;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetEventError::InvalidRecipient)
        );
    }

    #[test]
    fn event_property_reference_rejects_out_of_range_property_identifier() {
        let mut descriptor = enrollment(9, 5);
        descriptor.monitored_property.property_identifier = BACNET_MAX_PROPERTY_IDENTIFIER;
        assert!(descriptor.validate().is_ok());

        descriptor.monitored_property.property_identifier = BACNET_MAX_PROPERTY_IDENTIFIER + 1;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetEventError::InvalidObjectIdentifier)
        );
    }

    #[test]
    fn event_enrollment_rejects_object_types_outside_bacnet_identifier_width() {
        let mut descriptor = enrollment(1, 5);
        descriptor.monitored_object.object_type = BACNET_MAX_OBJECT_TYPE;
        assert_eq!(descriptor.validate(), Ok(()));

        descriptor.monitored_object.object_type = BACNET_MAX_OBJECT_TYPE + 1;
        assert_eq!(
            descriptor.validate(),
            Err(BacnetEventError::InvalidObjectIdentifier)
        );
    }

    #[test]
    fn event_detection_enable_round_trips_and_old_snapshots_default_disabled() {
        let enabled = enrollment(1, 5);
        assert!(enabled.event_detection_enable);
        let encoded = serde_json::to_value(&enabled).unwrap();
        let decoded: BacnetEventEnrollmentDescriptor =
            serde_json::from_value(encoded.clone()).unwrap();
        assert!(decoded.event_detection_enable);

        let mut legacy = encoded;
        legacy
            .as_object_mut()
            .unwrap()
            .remove("event_detection_enable");
        let decoded_legacy: BacnetEventEnrollmentDescriptor =
            serde_json::from_value(legacy).unwrap();
        assert!(!decoded_legacy.event_detection_enable);
    }

    #[test]
    fn event_enrollment_requires_a_real_notification_class() {
        let classes = BacnetNotificationClassTable::default();
        let mut events = BacnetEventEnrollmentTable::default();
        assert_eq!(
            events.insert(enrollment(1, 5), &classes),
            Err(BacnetEventError::MissingNotificationClass)
        );
        let mut classes = classes;
        classes.insert(notification_class(5)).unwrap();
        events.insert(enrollment(1, 5), &classes).unwrap();
        assert_eq!(events.validate(&classes), Ok(()));
    }

    #[test]
    fn notification_class_cannot_be_deleted_while_referenced() {
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(notification_class(5)).unwrap();
        let mut events = BacnetEventEnrollmentTable::default();
        events.insert(enrollment(1, 5), &classes).unwrap();
        assert_eq!(
            events.ensure_notification_class_unused(5),
            Err(BacnetEventError::NotificationClassInUse)
        );
        assert_eq!(events.remove(1).unwrap().notification_class.instance, 5);
        assert_eq!(events.ensure_notification_class_unused(5), Ok(()));
    }

    #[test]
    fn event_parameter_shape_must_match_event_type() {
        let mut descriptor = enrollment(1, 5);
        descriptor.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        assert_eq!(
            descriptor.validate(),
            Err(BacnetEventError::EventParameterMismatch)
        );
        descriptor.event_type = BacnetEventType::OutOfRange;
        assert_eq!(descriptor.validate(), Ok(()));
    }

    #[test]
    fn event_enrollment_descriptor_slot_matches_niagara_dynamic_folder() {
        assert_eq!(enrollment(1, 5).descriptor_slot_name(), "eventEnrollment1");
    }

    #[test]
    fn tables_round_trip_without_collapsing_event_object_families() {
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(notification_class(5)).unwrap();
        let encoded = serde_json::to_string(&classes).unwrap();
        let decoded: BacnetNotificationClassTable = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, classes);

        let mut events = BacnetEventEnrollmentTable::default();
        events.insert(enrollment(1, 5), &classes).unwrap();
        let encoded = serde_json::to_string(&events).unwrap();
        let decoded: BacnetEventEnrollmentTable = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, events);
    }

    #[test]
    fn notification_recipient_matches_niagara_midnight_time_range() {
        let mut recipient = notification_class(1).recipients.remove(0);
        recipient.valid_days_mask = 1 << 0; // Monday
        recipient.from_minutes = 22 * 60;
        recipient.to_minutes = 2 * 60;
        recipient.transitions_mask = BacnetEventTransition::ToOffnormal.mask();

        assert!(recipient.accepts_at(0, 22 * 60, BacnetEventTransition::ToOffnormal));
        assert!(recipient.accepts_at(0, 23 * 60 + 59, BacnetEventTransition::ToOffnormal));
        assert!(recipient.accepts_at(0, 0, BacnetEventTransition::ToOffnormal));
        assert!(recipient.accepts_at(0, 2 * 60, BacnetEventTransition::ToOffnormal));
        assert!(!recipient.accepts_at(0, 2 * 60 + 1, BacnetEventTransition::ToOffnormal));
        assert!(!recipient.accepts_at(1, 23 * 60, BacnetEventTransition::ToOffnormal));
        assert!(!recipient.accepts_at(0, 23 * 60, BacnetEventTransition::ToFault));
        assert!(!recipient.accepts_at(7, 23 * 60, BacnetEventTransition::ToOffnormal));
        assert!(!recipient.accepts_at(0, 1_440, BacnetEventTransition::ToOffnormal));
    }

    #[test]
    fn notification_recipient_equal_start_and_end_means_all_day_like_niagara() {
        let mut recipient = notification_class(1).recipients.remove(0);
        recipient.valid_days_mask = 1 << 4; // Friday
        recipient.from_minutes = 9 * 60;
        recipient.to_minutes = 9 * 60;
        assert!(recipient.validate().is_ok());

        for minute in [0, 1, 8 * 60 + 59, 9 * 60, 12 * 60, 23 * 60 + 59] {
            assert!(
                recipient.accepts_at(4, minute, BacnetEventTransition::ToOffnormal),
                "minute {minute} must be included by an equal-endpoint all-day range"
            );
        }
        assert!(!recipient.accepts_at(3, 12 * 60, BacnetEventTransition::ToOffnormal));
    }

    #[test]
    fn notification_recipient_treats_midnight_end_as_end_of_day() {
        let mut recipient = notification_class(1).recipients.remove(0);
        recipient.valid_days_mask = 1 << 2; // Wednesday
        recipient.from_minutes = 8 * 60;
        recipient.to_minutes = 0;
        assert!(recipient.validate().is_ok());
        assert!(recipient.accepts_at(2, 8 * 60, BacnetEventTransition::ToOffnormal));
        assert!(recipient.accepts_at(2, 1_439, BacnetEventTransition::ToOffnormal));
        // Niagara's midnight end-of-day boundary includes 00:00 itself.
        assert!(recipient.accepts_at(2, 0, BacnetEventTransition::ToOffnormal));
        assert!(!recipient.accepts_at(2, 7 * 60 + 59, BacnetEventTransition::ToOffnormal));
    }

    #[test]
    fn event_notification_outbox_filters_retries_and_round_trips() {
        let mut class = notification_class(5);
        class.priorities = [4, 9, 15];
        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(class.clone()).unwrap();
        let mut runtime = BacnetEventRuntimeState::default();
        let intent = runtime
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 100)
            .unwrap()
            .unwrap();
        let mut outbox = BacnetEventNotificationOutbox::default();
        let ids = outbox.enqueue_transition(intent, &class, 0, 720).unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(outbox.pending_len(), 1);
        let first = outbox.claim_next(1_000, 50).unwrap().unwrap();
        assert_eq!(first.attempt, 1);
        assert!(outbox.claim_next(1_025, 50).unwrap().is_none());
        let retry = outbox.claim_next(1_051, 50).unwrap().unwrap();
        assert_eq!(retry.delivery_id, first.delivery_id);
        assert_eq!(retry.attempt, 2);
        assert_eq!(
            outbox.complete(first.delivery_id, first.lease_generation, 1_052),
            Err(BacnetEventError::StaleDeliveryLease)
        );
        // Simulate a Worker crash while the second delivery lease is active.
        // The Station journal must retain the in-flight delivery and issue a
        // fresh lease after restart rather than treating it as completed.
        assert_eq!(outbox.pending_len(), 1);
        outbox.validate().unwrap();
        let encoded = serde_json::to_vec(&outbox).unwrap();
        let recovered: BacnetEventNotificationOutbox = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(recovered, outbox);
        let mut restarted = recovered;
        restarted.recover_after_restart();
        let after_restart = restarted.claim_next(10, 50).unwrap().unwrap();
        assert_eq!(after_restart.attempt, 3);
        assert!(after_restart.lease_generation > retry.lease_generation);
        restarted
            .complete(
                after_restart.delivery_id,
                after_restart.lease_generation,
                11,
            )
            .unwrap();
        assert_eq!(restarted.pending_len(), 0);
        assert!(restarted.claim_next(12, 50).unwrap().is_none());
        restarted.validate().unwrap();
    }
    #[test]
    fn event_notification_outbox_supports_bounded_failure_backoff() {
        let mut class = notification_class(5);
        class.priorities = [4, 9, 15];
        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(class.clone()).unwrap();
        let mut runtime = BacnetEventRuntimeState::default();
        let intent = runtime
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 100)
            .unwrap()
            .unwrap();
        let mut outbox = BacnetEventNotificationOutbox::default();
        let id = outbox.enqueue_transition(intent, &class, 0, 720).unwrap()[0];
        let first = outbox.claim_next(10_000, 500).unwrap().unwrap();
        let retry_at = outbox
            .fail_with_backoff(id, first.lease_generation, 10_100)
            .unwrap();
        assert_eq!(retry_at, 11_100);
        assert!(outbox.claim_next(11_099, 500).unwrap().is_none());
        let second = outbox.claim_next(11_100, 500).unwrap().unwrap();
        assert_eq!(second.attempt, 2);
        let retry_at = outbox
            .fail_with_backoff(id, second.lease_generation, 11_200)
            .unwrap();
        assert_eq!(retry_at, 13_200);
        outbox.recover_after_restart();
        let after_restart = outbox.claim_next(1, 500).unwrap().unwrap();
        assert_eq!(after_restart.attempt, 3);
        outbox.validate().unwrap();
    }

    #[test]
    fn event_notification_outbox_rejects_inconsistent_transition_intents() {
        let class = notification_class(5);
        let mut outbox = BacnetEventNotificationOutbox::default();
        let base = BacnetEventTransitionIntent {
            enrollment_instance: 1,
            notification_class_instance: 5,
            state: BacnetEventState::Offnormal,
            transition: BacnetEventTransition::ToOffnormal,
            priority: 1,
            acknowledgement_required: false,
            notify_type: BacnetNotifyType::Alarm,
            observed_monotonic_ms: 10,
        };
        assert_eq!(
            outbox.enqueue_transition(base, &class, 0, 60),
            Err(BacnetEventError::InvalidTransitionIntent)
        );
        let invalid_priority = BacnetEventTransitionIntent {
            priority: 16,
            acknowledgement_required: true,
            ..base
        };
        assert_eq!(
            outbox.enqueue_transition(invalid_priority, &class, 0, 60),
            Err(BacnetEventError::InvalidTransitionIntent)
        );
        assert_eq!(outbox.pending_len(), 0);
    }

    #[test]
    fn event_notification_outbox_enqueue_is_atomic_on_id_exhaustion_and_rejects_bad_time() {
        let mut class = notification_class(5);
        class.recipients = vec![
            BacnetNotificationRecipient {
                device_instance: 100,
                process_identifier: 1,
                valid_days_mask: 0x7f,
                from_minutes: 0,
                from_seconds: 0,
                from_hundredths: 0,
                to_minutes: 1_439,
                to_seconds: 59,
                to_hundredths: 99,
                transitions_mask: 0x07,
                issue_confirmed_notifications: true,
            },
            BacnetNotificationRecipient {
                device_instance: 101,
                process_identifier: 2,
                valid_days_mask: 0x7f,
                from_minutes: 0,
                from_seconds: 0,
                from_hundredths: 0,
                to_minutes: 1_439,
                to_seconds: 59,
                to_hundredths: 99,
                transitions_mask: 0x07,
                issue_confirmed_notifications: true,
            },
        ];
        let intent = BacnetEventTransitionIntent {
            enrollment_instance: 1,
            notification_class_instance: 5,
            state: BacnetEventState::Offnormal,
            transition: BacnetEventTransition::ToOffnormal,
            priority: 1,
            acknowledgement_required: true,
            notify_type: BacnetNotifyType::Alarm,
            observed_monotonic_ms: 10,
        };
        let mut outbox = BacnetEventNotificationOutbox {
            next_delivery_id: u64::MAX - 1,
            deliveries: BTreeMap::new(),
        };
        assert_eq!(
            outbox.enqueue_transition(intent, &class, 0, 60),
            Err(BacnetEventError::DeliveryIdExhausted)
        );
        assert_eq!(outbox.pending_len(), 0);
        assert_eq!(outbox.next_delivery_id, u64::MAX - 1);
        assert_eq!(
            outbox.enqueue_transition(intent, &class, 7, 60),
            Err(BacnetEventError::InvalidScheduleTime)
        );
        assert_eq!(outbox.pending_len(), 0);
    }

    #[test]
    fn event_notification_outbox_is_bounded_and_only_compacts_completed_receipts() {
        let class = notification_class(5);
        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(class.clone()).unwrap();
        let intent = BacnetEventRuntimeState::default()
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 1)
            .unwrap()
            .unwrap();
        let mut outbox = BacnetEventNotificationOutbox::default();
        let id = outbox.enqueue_transition(intent, &class, 0, 720).unwrap()[0];
        let delivery = outbox.deliveries.get_mut(&id).unwrap();
        delivery.completed = true;

        // Fill the retained receipt window. The next transition can evict
        // only the oldest completed record, never a pending notification.
        let template = outbox.deliveries.get(&id).unwrap().clone();
        for next_id in 2..=MAX_EVENT_NOTIFICATION_DELIVERIES as u64 {
            let mut receipt = template.clone();
            receipt.delivery_id = next_id;
            outbox.deliveries.insert(next_id, receipt);
        }
        outbox.next_delivery_id = MAX_EVENT_NOTIFICATION_DELIVERIES as u64;
        let new_ids = outbox.enqueue_transition(intent, &class, 0, 721).unwrap();
        assert_eq!(new_ids, vec![MAX_EVENT_NOTIFICATION_DELIVERIES as u64 + 1]);
        assert_eq!(outbox.deliveries.len(), MAX_EVENT_NOTIFICATION_DELIVERIES);
        assert!(!outbox.deliveries.contains_key(&1));
        assert!(outbox.validate().is_ok());

        // A full outbox containing pending work fails atomically.
        for item in outbox.deliveries.values_mut() {
            item.completed = false;
        }
        let before = outbox.clone();
        assert_eq!(
            outbox.enqueue_transition(intent, &class, 0, 722),
            Err(BacnetEventError::EventNotificationOutboxFull)
        );
        assert_eq!(outbox, before);
    }

    #[test]
    fn event_notification_outbox_claim_is_atomic_on_counter_and_clock_overflow() {
        let class = notification_class(5);
        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(class.clone()).unwrap();
        let intent = BacnetEventRuntimeState::default()
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 1)
            .unwrap()
            .unwrap();
        let mut outbox = BacnetEventNotificationOutbox::default();
        let id = outbox.enqueue_transition(intent, &class, 0, 720).unwrap()[0];

        let delivery = outbox.deliveries.get_mut(&id).unwrap();
        delivery.attempt = u32::MAX;
        delivery.lease_generation = 7;
        assert_eq!(
            outbox.claim_next(100, 50),
            Err(BacnetEventError::DeliveryAttemptExhausted)
        );
        let delivery = outbox.deliveries.get(&id).unwrap();
        assert_eq!(delivery.attempt, u32::MAX);
        assert_eq!(delivery.lease_generation, 7);
        assert_eq!(delivery.lease_until_monotonic_ms, None);

        let delivery = outbox.deliveries.get_mut(&id).unwrap();
        delivery.attempt = 1;
        delivery.lease_generation = u64::MAX;
        assert_eq!(
            outbox.claim_next(100, 50),
            Err(BacnetEventError::DeliveryAttemptExhausted)
        );
        let delivery = outbox.deliveries.get(&id).unwrap();
        assert_eq!(delivery.attempt, 1);
        assert_eq!(delivery.lease_generation, u64::MAX);
        assert_eq!(delivery.lease_until_monotonic_ms, None);

        let delivery = outbox.deliveries.get_mut(&id).unwrap();
        delivery.lease_generation = 2;
        assert_eq!(
            outbox.claim_next(u64::MAX - 10, 50),
            Err(BacnetEventError::DeliveryLeaseExhausted)
        );
        let delivery = outbox.deliveries.get(&id).unwrap();
        assert_eq!(delivery.attempt, 1);
        assert_eq!(delivery.lease_generation, 2);
        assert_eq!(delivery.lease_until_monotonic_ms, None);
    }

    #[test]
    fn event_notification_outbox_expires_leases_at_the_exact_deadline() {
        let class = notification_class(5);
        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(class.clone()).unwrap();
        let intent = BacnetEventRuntimeState::default()
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 1)
            .unwrap()
            .unwrap();
        let mut outbox = BacnetEventNotificationOutbox::default();
        let id = outbox.enqueue_transition(intent, &class, 0, 720).unwrap()[0];
        let first = outbox.claim_next(100, 50).unwrap().unwrap();
        assert_eq!(first.delivery_id, id);
        assert_eq!(first.lease_until_monotonic_ms, Some(150));

        // claim_next considers deadline == now expired; settlement must use
        // the same half-open lease interval [start, deadline).
        assert_eq!(
            outbox.complete(id, first.lease_generation, 150),
            Err(BacnetEventError::DeliveryLeaseExpired)
        );
        assert_eq!(
            outbox.fail(id, first.lease_generation, 150),
            Err(BacnetEventError::DeliveryLeaseExpired)
        );
        let retry = outbox.claim_next(150, 50).unwrap().unwrap();
        assert_eq!(retry.delivery_id, id);
        assert_eq!(retry.attempt, 2);
        outbox.complete(id, retry.lease_generation, 199).unwrap();
    }

    #[test]
    fn event_notification_outbox_rejects_stale_settlement_after_completion() {
        let class = notification_class(5);
        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(class.clone()).unwrap();
        let intent = BacnetEventRuntimeState::default()
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 1)
            .unwrap()
            .unwrap();
        let mut outbox = BacnetEventNotificationOutbox::default();
        let id = outbox.enqueue_transition(intent, &class, 0, 720).unwrap()[0];
        let lease = outbox.claim_next(100, 50).unwrap().unwrap();
        outbox.complete(id, lease.lease_generation, 101).unwrap();

        let stale_generation = lease.lease_generation + 1;
        assert_eq!(
            outbox.complete(id, stale_generation, 102),
            Err(BacnetEventError::StaleDeliveryLease)
        );
        assert_eq!(
            outbox.fail(id, stale_generation, 102),
            Err(BacnetEventError::StaleDeliveryLease)
        );
        // Idempotent settlement remains valid for the generation that
        // actually completed the delivery.
        outbox.complete(id, lease.lease_generation, 102).unwrap();
        outbox.validate().unwrap();
    }

    #[test]
    fn event_notification_outbox_rejects_completed_delivery_with_active_lease() {
        let class = notification_class(5);
        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(class.clone()).unwrap();
        let intent = BacnetEventRuntimeState::default()
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 1)
            .unwrap()
            .unwrap();
        let mut outbox = BacnetEventNotificationOutbox::default();
        let id = outbox.enqueue_transition(intent, &class, 0, 720).unwrap()[0];
        outbox.claim_next(100, 50).unwrap().unwrap();

        let delivery = outbox.deliveries.get_mut(&id).unwrap();
        delivery.completed = true;
        assert_eq!(outbox.validate(), Err(BacnetEventError::InvalidDescriptor));
    }

    #[test]
    fn event_notification_outbox_rejects_out_of_range_object_identifiers() {
        let class = notification_class(7);
        let mut outbox = BacnetEventNotificationOutbox::default();
        let intent = BacnetEventTransitionIntent {
            enrollment_instance: BACNET_MAX_OBJECT_INSTANCE + 1,
            notification_class_instance: class.id.instance,
            state: BacnetEventState::Offnormal,
            transition: BacnetEventTransition::ToOffnormal,
            priority: class.priority_for(BacnetEventTransition::ToOffnormal),
            acknowledgement_required: class
                .acknowledgement_required_for(BacnetEventTransition::ToOffnormal),
            notify_type: BacnetNotifyType::Alarm,
            observed_monotonic_ms: 1,
        };
        assert_eq!(
            outbox.enqueue_transition(intent, &class, 0, 0),
            Err(BacnetEventError::InvalidTransitionIntent)
        );

        let mut corrupt = BacnetEventNotificationOutbox {
            next_delivery_id: 1,
            ..BacnetEventNotificationOutbox::default()
        };
        corrupt.deliveries.insert(
            1,
            BacnetEventNotificationDelivery {
                delivery_id: 1,
                intent: BacnetEventTransitionIntent {
                    enrollment_instance: 1,
                    notification_class_instance: BACNET_MAX_OBJECT_INSTANCE + 1,
                    state: BacnetEventState::Offnormal,
                    transition: BacnetEventTransition::ToOffnormal,
                    priority: 1,
                    acknowledgement_required: false,
                    notify_type: BacnetNotifyType::Alarm,
                    observed_monotonic_ms: 1,
                },
                recipient: class.recipients[0].clone(),
                attempt: 0,
                lease_generation: 0,
                lease_until_monotonic_ms: None,
                completed: false,
            },
        );
        assert_eq!(corrupt.validate(), Err(BacnetEventError::InvalidDescriptor));
    }

    #[test]
    fn event_runtime_does_not_consume_transition_when_notification_class_is_missing() {
        let mut enrollment = enrollment(44, 99);
        enrollment.event_parameters = BacnetEventParameters::ChangeOfValue {
            time_delay_seconds: 5,
            increment: 0.5,
        };
        let empty_classes = BacnetNotificationClassTable::default();
        let mut runtime = BacnetEventRuntimeState::default();

        assert_eq!(
            runtime.observe(
                &enrollment,
                &empty_classes,
                BacnetEventState::Offnormal,
                1_000
            ),
            Ok(None)
        );
        assert_eq!(
            runtime.observe(
                &enrollment,
                &empty_classes,
                BacnetEventState::Offnormal,
                6_000
            ),
            Err(BacnetEventError::MissingNotificationClass)
        );
        assert_eq!(runtime.state(44), BacnetEventState::Normal);

        let mut classes = BacnetNotificationClassTable::default();
        classes.insert(notification_class(99)).unwrap();
        let intent = runtime
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 6_000)
            .unwrap()
            .expect("the pending transition must survive the missing dependency");
        assert_eq!(intent.transition, BacnetEventTransition::ToOffnormal);
        assert_eq!(runtime.state(44), BacnetEventState::Offnormal);
    }

    #[test]
    fn event_runtime_snapshot_recovery_discards_old_monotonic_delay_candidates() {
        let classes = BacnetNotificationClassTable::default();
        let mut enrollment = enrollment(44, 99);
        enrollment.event_parameters = BacnetEventParameters::ChangeOfValue {
            time_delay_seconds: 5,
            increment: 0.5,
        };
        let mut runtime = BacnetEventRuntimeState::default();
        assert_eq!(
            runtime.observe(&enrollment, &classes, BacnetEventState::Offnormal, 1_000),
            Ok(None)
        );
        assert_eq!(runtime.pending.get(&44).unwrap().since_monotonic_ms, 1_000);

        let snapshot = serde_json::to_vec(&runtime).unwrap();
        let mut recovered: BacnetEventRuntimeState = serde_json::from_slice(&snapshot).unwrap();
        recovered.recover_after_restart();

        assert!(recovered.pending.is_empty());
        assert_eq!(recovered.state(44), BacnetEventState::Normal);
        // A new boot starts a fresh delay window instead of comparing its
        // monotonic clock against the previous process's timestamp.
        assert_eq!(
            recovered.observe(&enrollment, &classes, BacnetEventState::Offnormal, 0),
            Ok(None)
        );
        assert_eq!(recovered.pending.get(&44).unwrap().since_monotonic_ms, 0);
        assert_eq!(
            recovered.observe(&enrollment, &classes, BacnetEventState::Offnormal, 4_999),
            Ok(None)
        );
    }

    #[test]
    fn event_runtime_applies_niagara_time_delay_and_separates_detection_from_notification() {
        let mut classes = BacnetNotificationClassTable::default();
        let mut class = notification_class(5);
        class.priorities = [4, 9, 15];
        classes.insert(class).unwrap();

        let mut enrollment = enrollment(1, 5);
        enrollment.event_type = BacnetEventType::OutOfRange;
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 5,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };

        let mut runtime = BacnetEventRuntimeState::default();
        assert_eq!(
            runtime
                .observe(&enrollment, &classes, BacnetEventState::Offnormal, 1_000)
                .unwrap(),
            None
        );
        assert_eq!(runtime.state(1), BacnetEventState::Normal);
        assert_eq!(
            runtime
                .observe(&enrollment, &classes, BacnetEventState::Offnormal, 5_999)
                .unwrap(),
            None
        );
        let intent = runtime
            .observe(&enrollment, &classes, BacnetEventState::Offnormal, 6_000)
            .unwrap()
            .unwrap();
        assert_eq!(intent.transition, BacnetEventTransition::ToOffnormal);
        assert_eq!(intent.priority, 4);
        assert!(intent.acknowledgement_required);
        assert_eq!(runtime.state(1), BacnetEventState::Offnormal);

        // Detection disabled freezes Event_State and clears a pending candidate.
        enrollment.event_detection_enable = false;
        assert_eq!(
            runtime
                .observe(&enrollment, &classes, BacnetEventState::Fault, 7_000)
                .unwrap(),
            None
        );
        assert_eq!(runtime.state(1), BacnetEventState::Offnormal);

        // Event_Enable suppresses notification only; the state transition remains.
        enrollment.event_detection_enable = true;
        enrollment.event_enable_mask = BacnetEventTransition::ToOffnormal.mask();
        enrollment.event_parameters = BacnetEventParameters::OutOfRange {
            time_delay_seconds: 0,
            low_limit: 0.0,
            high_limit: 100.0,
            deadband: 1.0,
        };
        assert_eq!(
            runtime
                .observe(&enrollment, &classes, BacnetEventState::Normal, 8_000)
                .unwrap(),
            None
        );
        assert_eq!(runtime.state(1), BacnetEventState::Normal);
    }
}
