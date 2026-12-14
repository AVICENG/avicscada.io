//! Typed BACnet point address contract recovered from Niagara BACnet point
//! proxy metadata (objectId, propertyId, propertyArrayIndex, dataType).
//!
//! This is an AVIC-native contract. It does not import or execute Niagara Java.
//! The canonical Station Point stores the versioned encoding in
//! PointOwner::Physical::source_binding; consumers must decode and validate it
//! before constructing a C-worker read request.

use crate::station_model::{Point, PointOwner, ScalarType};
use serde::{Deserialize, Serialize};

pub const BACNET_POINT_BINDING_PREFIX: &str = "bacnet-point:v1:";
pub const MAX_BACNET_OBJECT_INSTANCE: u32 = 4_194_303;
pub const MAX_BACNET_OBJECT_TYPE: u16 = 1023;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BacnetDataType {
    Boolean,
    Unsigned,
    Signed,
    Real,
    Double,
    Enumerated,
    CharacterString,
    OctetString,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacnetPointBinding {
    /// BACnet Device object instance of the owning device.
    pub device_instance: u32,
    /// BACnet object type number, kept numeric to preserve vendor object types.
    pub object_type: u16,
    /// Instance number within the BACnet object type.
    pub object_instance: u32,
    /// BACnet property identifier (standard or vendor-specific).
    pub property_id: u32,
    /// None means the whole property; Some(0) is array element zero.
    pub array_index: Option<u32>,
    pub data_type: BacnetDataType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BacnetPointBindingError {
    InvalidDeviceInstance,
    InvalidObjectType,
    InvalidObjectInstance,
    InvalidPropertyId,
    InvalidPointOwner,
    PointTypeMismatch,
    InvalidEncoding,
}

impl BacnetPointBinding {
    pub fn validate(&self) -> Result<(), BacnetPointBindingError> {
        if self.device_instance > MAX_BACNET_OBJECT_INSTANCE {
            return Err(BacnetPointBindingError::InvalidDeviceInstance);
        }
        if self.object_type > MAX_BACNET_OBJECT_TYPE {
            return Err(BacnetPointBindingError::InvalidObjectType);
        }
        if self.object_instance > MAX_BACNET_OBJECT_INSTANCE {
            return Err(BacnetPointBindingError::InvalidObjectInstance);
        }
        if self.property_id > u16::MAX as u32 {
            return Err(BacnetPointBindingError::InvalidPropertyId);
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<String, BacnetPointBindingError> {
        self.validate()?;
        let json = serde_json::to_string(self)
            .map_err(|_| BacnetPointBindingError::InvalidEncoding)?;
        Ok(format!("{BACNET_POINT_BINDING_PREFIX}{json}"))
    }

    pub fn decode(value: &str) -> Result<Self, BacnetPointBindingError> {
        let json = value
            .strip_prefix(BACNET_POINT_BINDING_PREFIX)
            .ok_or(BacnetPointBindingError::InvalidEncoding)?;
        let binding: Self =
            serde_json::from_str(json).map_err(|_| BacnetPointBindingError::InvalidEncoding)?;
        binding.validate()?;
        Ok(binding)
    }

    /// Check that the address belongs to the exact canonical Station device
    /// and that the protocol datatype is representable by the Point scalar.
    pub fn validate_for_point(
        &self,
        point: &Point,
        expected_network_id: &str,
        expected_driver_id: &str,
        expected_device_id: &str,
    ) -> Result<(), BacnetPointBindingError> {
        self.validate()?;
        match &point.owner {
            PointOwner::Physical {
                network_id,
                driver_id,
                device_id,
                source_binding,
            } if network_id == expected_network_id
                && driver_id == expected_driver_id
                && device_id == expected_device_id =>
            {
                let stored = Self::decode(source_binding)?;
                if stored != *self {
                    return Err(BacnetPointBindingError::InvalidPointOwner);
                }
            }
            _ => return Err(BacnetPointBindingError::InvalidPointOwner),
        }
        let compatible = matches!(
            (self.data_type, point.value_type.scalar),
            (BacnetDataType::Boolean, ScalarType::Bool)
                | (BacnetDataType::Unsigned, ScalarType::U32)
                | (BacnetDataType::Signed, ScalarType::I32)
                | (BacnetDataType::Real, ScalarType::F32)
                | (BacnetDataType::Double, ScalarType::F64)
                | (BacnetDataType::Enumerated, ScalarType::U32)
                | (BacnetDataType::CharacterString, ScalarType::String)
        );
        if !compatible {
            return Err(BacnetPointBindingError::PointTypeMismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station_model::{
        PointAccess, PointDirection, PointOwner, PointValueType, QualitySemantics, UnitDimension,
    };

    fn point(binding: String) -> Point {
        Point {
            id: "zone-temp".into(),
            name: "Zone Temperature".into(),
            revision: 1,
            value_type: PointValueType {
                scalar: ScalarType::F32,
                dimension: UnitDimension::Temperature,
                unit_code: "degC".into(),
            },
            direction: PointDirection::Input,
            access: PointAccess::ReadOnly,
            owner: PointOwner::Physical {
                network_id: "bacnet-net".into(),
                driver_id: "bacnet-ip".into(),
                device_id: "ahu-1".into(),
                source_binding: binding,
            },
            quality_semantics: QualitySemantics::ReportedBySource,
        }
    }

    #[test]
    fn versioned_binding_round_trips_array_index_and_property() {
        let binding = BacnetPointBinding {
            device_instance: 1201,
            object_type: 0,
            object_instance: 7,
            property_id: 85,
            array_index: Some(0),
            data_type: BacnetDataType::Real,
        };
        let encoded = binding.encode().unwrap();
        assert_eq!(BacnetPointBinding::decode(&encoded).unwrap(), binding);
        binding
            .validate_for_point(
                &point(encoded),
                "bacnet-net",
                "bacnet-ip",
                "ahu-1",
            )
            .unwrap();
    }

    #[test]
    fn binding_rejects_wrong_device_or_scalar() {
        let binding = BacnetPointBinding {
            device_instance: 1201,
            object_type: 0,
            object_instance: 7,
            property_id: 85,
            array_index: None,
            data_type: BacnetDataType::Real,
        };
        let encoded = binding.encode().unwrap();
        let p = point(encoded);
        assert_eq!(
            binding.validate_for_point(&p, "other-network", "bacnet-ip", "ahu-1"),
            Err(BacnetPointBindingError::InvalidPointOwner)
        );
        let mut wrong_type = p;
        wrong_type.value_type.scalar = ScalarType::U32;
        assert_eq!(
            binding.validate_for_point(&wrong_type, "bacnet-net", "bacnet-ip", "ahu-1"),
            Err(BacnetPointBindingError::PointTypeMismatch)
        );
    }

    #[test]
    fn binding_rejects_out_of_range_object_instance() {
        let binding = BacnetPointBinding {
            device_instance: 1,
            object_type: 0,
            object_instance: MAX_BACNET_OBJECT_INSTANCE + 1,
            property_id: 85,
            array_index: None,
            data_type: BacnetDataType::Real,
        };
        assert_eq!(
            binding.validate(),
            Err(BacnetPointBindingError::InvalidObjectInstance)
        );
    }
}
