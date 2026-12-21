//! Typed BACnet point address contract recovered from Niagara BACnet point
//! proxy metadata (objectId, propertyId, propertyArrayIndex, dataType).
//!
//! This is an AVIC-native contract. It does not import or execute Niagara Java.
//! The canonical Station Point remains the existing Station model with
//! BacnetProxyExt. This type is a validated discovery/worker DTO only; it is
//! never stored as a second point address or substituted for ProxyExt.

use crate::station_model::{BacnetProxyExt, Point, PointOwner, ScalarType};
use serde::{Deserialize, Serialize};

pub const MAX_BACNET_OBJECT_INSTANCE: u32 = 4_194_302;
pub const MAX_BACNET_OBJECT_TYPE: u16 = 63;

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
    pub object_type: u32,
    /// Instance number within the BACnet object type.
    pub object_instance: u32,
    /// BACnet property identifier (standard or vendor-specific).
    pub property_id: u32,
    /// None means the whole property; Some(0) is the array-length probe and is not a Point.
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
        if self.object_type > u32::from(MAX_BACNET_OBJECT_TYPE) {
            return Err(BacnetPointBindingError::InvalidObjectType);
        }
        if self.object_instance > MAX_BACNET_OBJECT_INSTANCE {
            return Err(BacnetPointBindingError::InvalidObjectInstance);
        }
        if self.property_id > 4_194_303 {
            return Err(BacnetPointBindingError::InvalidPropertyId);
        }
        if self.array_index.is_some_and(|index| index > 4_194_303) {
            return Err(BacnetPointBindingError::InvalidPropertyId);
        }
        Ok(())
    }

    /// Project the transient discovery DTO onto Niagara's canonical ProxyExt.
    /// Array index zero is the array-length probe, never a configured point.
    pub fn to_proxy_ext(&self, write_priority: u8) -> Result<BacnetProxyExt, BacnetPointBindingError> {
        self.validate()?;
        if self.array_index == Some(0) {
            return Err(BacnetPointBindingError::InvalidPropertyId);
        }
        let proxy = BacnetProxyExt {
            device_instance: self.device_instance,
            object_type: self.object_type,
            object_instance: self.object_instance,
            property_id: self.property_id,
            array_index: self.array_index,
            write_priority,
        };
        if !proxy.is_valid() {
            return Err(BacnetPointBindingError::InvalidPropertyId);
        }
        Ok(proxy)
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
                ..
            } if network_id == expected_network_id
                && driver_id == expected_driver_id
                && device_id == expected_device_id =>
            {
                let expected_proxy = self.to_proxy_ext(
                    point.bacnet_proxy.as_ref().map_or(16, |proxy| proxy.write_priority),
                )?;
                if point.bacnet_proxy.as_ref() != Some(&expected_proxy) {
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

    fn point(proxy: BacnetProxyExt) -> Point {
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
                source_binding: "bacnet-proxy".into(),
            },
            quality_semantics: QualitySemantics::ReportedBySource,
            bacnet_proxy: Some(proxy),
        }
    }

    #[test]
    fn binding_projects_exact_proxy_array_index_and_property() {
        let binding = BacnetPointBinding {
            device_instance: 1201,
            object_type: 0,
            object_instance: 7,
            property_id: 85,
            array_index: Some(1),
            data_type: BacnetDataType::Real,
        };
        let proxy = binding.to_proxy_ext(16).unwrap();
        binding
            .validate_for_point(&point(proxy), "bacnet-net", "bacnet-ip", "ahu-1")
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
        let p = point(binding.to_proxy_ext(16).unwrap());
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
