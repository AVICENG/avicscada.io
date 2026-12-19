//! Rust-owned BACnet confirmed-service dispatch for the Niagara-derived Server model.
//!
//! The C Worker is responsible for BACnet APDU framing/decoding and response
//! encoding only. This module is the narrow typed boundary into Rust-owned
//! ReadProperty, ReadPropertyMultiple, WriteProperty and
//! WritePropertyMultiple semantics. The caller must supply the live Station
//! device snapshot and trusted principal context obtained from Rust session
//! state; neither is accepted from a BACnet packet.
//!
//! This module does not claim that the current C Worker has registered these
//! server handlers or that APDU transport is enabled. That wiring is a
//! separate integration step and must preserve the same trust boundary.

use serde::{Deserialize, Serialize};

use crate::bacnet_server_contract::{BacnetObjectId, BacnetServerDevice, BacnetServerValue};
use crate::bacnet_server_read::{
    read_property, read_property_multiple, BacnetReadAccessSpecification,
    BacnetReadPropertyAck, BacnetReadPropertyError, BacnetReadPropertyMultipleAck,
    BacnetReadPropertyMultipleError, BacnetReadPropertyRequest,
};
use crate::bacnet_server_write::{
    write_property, write_property_multiple, BacnetWriteAuditEvent,
    BacnetWriteAuthorizationRequest, BacnetWritePrincipal, BacnetWritePropertyAck,
    BacnetWritePropertyMultipleAck, BacnetWritePropertyRequest, BacnetServerWriteError,
    BACNET_MAX_WRITE_PROPERTY_MULTIPLE_ITEMS,
};

pub const BACNET_SERVER_MAX_RPM_OBJECTS: usize = 256;
pub const BACNET_SERVER_MAX_RPM_PROPERTIES: usize = 4096;
pub const BACNET_SERVER_MAX_WPM_PROPERTIES: usize = BACNET_MAX_WRITE_PROPERTY_MULTIPLE_ITEMS;

/// Identity and authority are deliberately absent. Source address is
/// transport metadata; principal and lease context come from Rust Runtime.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "service", rename_all = "snake_case", deny_unknown_fields)]
pub enum BacnetServerServiceRequest {
    ReadProperty {
        object: BacnetObjectId,
        property_id: u32,
        array_index: Option<u32>,
    },
    ReadPropertyMultiple {
        specifications: Vec<BacnetReadAccessSpecification>,
    },
    WriteProperty {
        object: BacnetObjectId,
        property_id: u32,
        array_index: Option<u32>,
        value: BacnetServerValue,
        priority: Option<u8>,
    },
    WritePropertyMultiple {
        writes: Vec<BacnetServerWriteItem>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetServerWriteItem {
    pub object: BacnetObjectId,
    pub property_id: u32,
    pub array_index: Option<u32>,
    pub value: BacnetServerValue,
    pub priority: Option<u8>,
}

impl BacnetServerServiceRequest {
    /// Reject excessive fan-out before allocating response structures.
    pub fn validate_bounds(&self) -> Result<(), BacnetServerServiceError> {
        match self {
            Self::ReadProperty { .. } | Self::WriteProperty { .. } => Ok(()),
            Self::ReadPropertyMultiple { specifications } => {
                if specifications.is_empty() {
                    return Err(BacnetServerServiceError::EmptyRequest);
                }
                if specifications.len() > BACNET_SERVER_MAX_RPM_OBJECTS {
                    return Err(BacnetServerServiceError::TooManyObjects);
                }
                let mut count = 0usize;
                for specification in specifications {
                    if specification.properties.is_empty() {
                        return Err(BacnetServerServiceError::EmptyPropertyList);
                    }
                    count = count
                        .checked_add(specification.properties.len())
                        .ok_or(BacnetServerServiceError::TooManyProperties)?;
                    if count > BACNET_SERVER_MAX_RPM_PROPERTIES {
                        return Err(BacnetServerServiceError::TooManyProperties);
                    }
                }
                Ok(())
            }
            Self::WritePropertyMultiple { writes } => {
                if writes.is_empty() {
                    return Err(BacnetServerServiceError::EmptyRequest);
                }
                if writes.len() > BACNET_SERVER_MAX_WPM_PROPERTIES {
                    return Err(BacnetServerServiceError::TooManyWrites);
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "service_ack", content = "value", rename_all = "snake_case")]
pub enum BacnetServerServiceAck {
    ReadProperty(BacnetReadPropertyAck),
    ReadPropertyMultiple(BacnetReadPropertyMultipleAck),
    WriteProperty(BacnetWritePropertyAck),
    WritePropertyMultiple(BacnetWritePropertyMultipleAck),
}

#[derive(Clone, Debug, PartialEq)]
pub enum BacnetServerServiceError {
    EmptyRequest,
    EmptyPropertyList,
    TooManyObjects,
    TooManyProperties,
    TooManyWrites,
    ReadProperty(BacnetReadPropertyError),
    ReadPropertyMultiple(BacnetReadPropertyMultipleError),
    WriteProperty(BacnetServerWriteError),
}

impl From<BacnetReadPropertyError> for BacnetServerServiceError {
    fn from(value: BacnetReadPropertyError) -> Self {
        Self::ReadProperty(value)
    }
}

impl From<BacnetReadPropertyMultipleError> for BacnetServerServiceError {
    fn from(value: BacnetReadPropertyMultipleError) -> Self {
        Self::ReadPropertyMultiple(value)
    }
}

/// Dispatch against the canonical Rust Server model. Principal context is
/// injected by the trusted Runtime, never decoded from APDU data.
pub fn dispatch_server_service<Authorize, Audit>(
    device: &mut BacnetServerDevice,
    principal: &BacnetWritePrincipal,
    request: BacnetServerServiceRequest,
    mut authorize: Authorize,
    mut audit: Audit,
) -> Result<BacnetServerServiceAck, BacnetServerServiceError>
where
    Authorize: FnMut(&BacnetWriteAuthorizationRequest) -> Result<(), String>,
    Audit: FnMut(&[BacnetWriteAuditEvent]) -> Result<(), String>,
{
    request.validate_bounds()?;
    match request {
        BacnetServerServiceRequest::ReadProperty {
            object,
            property_id,
            array_index,
        } => Ok(BacnetServerServiceAck::ReadProperty(read_property(
            device,
            BacnetReadPropertyRequest {
                object,
                property_id,
                array_index,
            },
        )?)),
        BacnetServerServiceRequest::ReadPropertyMultiple { specifications } => {
            Ok(BacnetServerServiceAck::ReadPropertyMultiple(
                read_property_multiple(device, &specifications)?,
            ))
        }
        BacnetServerServiceRequest::WriteProperty {
            object,
            property_id,
            array_index,
            value,
            priority,
        } => Ok(BacnetServerServiceAck::WriteProperty(
            write_property(
                device,
                principal,
                BacnetWritePropertyRequest {
                    object,
                    property_id,
                    array_index,
                    value,
                    priority,
                },
                &mut authorize,
                &mut audit,
            )
            .map_err(BacnetServerServiceError::WriteProperty)?,
        )),
        BacnetServerServiceRequest::WritePropertyMultiple { writes } => {
            let writes = writes
                .into_iter()
                .map(|write| BacnetWritePropertyRequest {
                    object: write.object,
                    property_id: write.property_id,
                    array_index: write.array_index,
                    value: write.value,
                    priority: write.priority,
                })
                .collect::<Vec<_>>();
            Ok(BacnetServerServiceAck::WritePropertyMultiple(
                write_property_multiple(
                    device,
                    principal,
                    &writes,
                    &mut authorize,
                    &mut audit,
                )
                .map_err(BacnetServerServiceError::WriteProperty)?,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn service_envelope_round_trips_without_authority_fields() {
        let request = BacnetServerServiceRequest::ReadProperty {
            object: BacnetObjectId {
                object_type: 8,
                instance: 42,
            },
            property_id: 85,
            array_index: None,
        };
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["service"], json!("read_property"));
        assert!(encoded.get("principal_id").is_none());
        assert!(encoded.get("lease_epoch").is_none());
        assert_eq!(
            serde_json::from_value::<BacnetServerServiceRequest>(encoded).unwrap(),
            request
        );
    }

    #[test]
    fn rpm_bounds_reject_empty_and_excessive_requests() {
        let empty = BacnetServerServiceRequest::ReadPropertyMultiple {
            specifications: Vec::new(),
        };
        assert_eq!(
            empty.validate_bounds(),
            Err(BacnetServerServiceError::EmptyRequest)
        );

        let empty_properties = BacnetServerServiceRequest::ReadPropertyMultiple {
            specifications: vec![BacnetReadAccessSpecification {
                object: BacnetObjectId {
                    object_type: 8,
                    instance: 1,
                },
                properties: Vec::new(),
            }],
        };
        assert_eq!(
            empty_properties.validate_bounds(),
            Err(BacnetServerServiceError::EmptyPropertyList)
        );

        let too_many = BacnetServerServiceRequest::ReadPropertyMultiple {
            specifications: (0..=BACNET_SERVER_MAX_RPM_OBJECTS)
                .map(|instance| BacnetReadAccessSpecification {
                    object: BacnetObjectId {
                        object_type: 8,
                        instance: instance as u32,
                    },
                    properties: vec![crate::bacnet_server_read::BacnetPropertyReference {
                        property_id: 85,
                        array_index: None,
                    }],
                })
                .collect(),
        };
        assert_eq!(
            too_many.validate_bounds(),
            Err(BacnetServerServiceError::TooManyObjects)
        );
    }

    #[test]
    fn wpm_bounds_reject_empty_and_excessive_requests() {
        let empty = BacnetServerServiceRequest::WritePropertyMultiple {
            writes: Vec::new(),
        };
        assert_eq!(
            empty.validate_bounds(),
            Err(BacnetServerServiceError::EmptyRequest)
        );

        let too_many = BacnetServerServiceRequest::WritePropertyMultiple {
            writes: (0..=BACNET_SERVER_MAX_WPM_PROPERTIES)
                .map(|instance| BacnetServerWriteItem {
                    object: BacnetObjectId {
                        object_type: 8,
                        instance: instance as u32,
                    },
                    property_id: 85,
                    array_index: None,
                    value: BacnetServerValue::Unsigned(1),
                    priority: None,
                })
                .collect(),
        };
        assert_eq!(
            too_many.validate_bounds(),
            Err(BacnetServerServiceError::TooManyWrites)
        );
    }

    #[test]
    fn decoded_write_cannot_supply_its_own_principal_or_authority() {
        let mut encoded = serde_json::to_value(BacnetServerServiceRequest::WriteProperty {
            object: BacnetObjectId {
                object_type: 8,
                instance: 7,
            },
            property_id: 85,
            array_index: None,
            value: BacnetServerValue::Unsigned(10),
            priority: Some(8),
        })
        .unwrap();
        encoded["principal_id"] = json!("attacker");
        assert!(serde_json::from_value::<BacnetServerServiceRequest>(encoded).is_err());
    }
}
