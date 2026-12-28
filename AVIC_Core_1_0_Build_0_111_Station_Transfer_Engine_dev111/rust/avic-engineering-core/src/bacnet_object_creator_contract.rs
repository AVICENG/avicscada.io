//! Niagara BACnet server object creator/deletor capability tables.
//!
//! Ported from BScheduleCreator, BCalendarCreator, BTrendLogCreator and their
//! corresponding deletors. These are Station-side admission rules; C Worker
//! remains a BACnet wire executor and does not own object lifecycle policy.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NiagaraCreatableObject {
    Calendar,
    Schedule,
    TrendLog,
}

impl NiagaraCreatableObject {
    pub const fn object_type(self) -> u16 {
        match self { Self::Calendar => 6, Self::Schedule => 17, Self::TrendLog => 20 }
    }

    pub const fn initial_properties(self) -> &'static [u32] {
        match self {
            Self::Calendar => &[77, 28, 23],
            Self::Schedule => &[77, 32, 123, 38, 54, 88, 81, 28, 85, 174],
            Self::TrendLog => &[77, 28, 133, 142, 143, 132, 134, 128, 127, 144, 137, 17, 35, 72],
        }
    }

    pub const fn writable_properties(self) -> &'static [u32] {
        match self {
            Self::Calendar => &[77, 28, 23, 75, 79, 85, 6, 371],
            Self::Schedule => &[75, 79, 371, 77, 32, 123, 38, 54, 88, 111, 103, 81, 28, 85, 174],
            Self::TrendLog => &[77, 28, 132, 134, 17, 144, 133, 141, 35, 72, 137, 0, 130, 351, 140, 173, 353, 205, 142, 143, 127, 128],
        }
    }

    pub const fn supports_delete(self) -> bool { true }

    pub fn accepts_initial_property(self, property_id: u32) -> bool {
        self.initial_properties().contains(&property_id)
    }

    pub fn accepts_write_property(self, property_id: u32) -> bool {
        self.writable_properties().contains(&property_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraObjectCreatorError {
    UnsupportedObjectType,
    UnsupportedInitialProperty,
    UnsupportedWriteProperty,
    InvalidObjectInstance,
    InvalidGeneration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraDynamicObjectRequest {
    pub object_type: u16,
    pub object_instance: u32,
    pub device_generation: u64,
    pub initial_property_ids: Vec<u32>,
}

impl NiagaraDynamicObjectRequest {
    pub fn validate(&self) -> Result<NiagaraCreatableObject, NiagaraObjectCreatorError> {
        if self.object_instance > 4_194_302 {
            return Err(NiagaraObjectCreatorError::InvalidObjectInstance);
        }
        if self.device_generation == 0 {
            return Err(NiagaraObjectCreatorError::InvalidGeneration);
        }
        let kind = match self.object_type {
            6 => NiagaraCreatableObject::Calendar,
            17 => NiagaraCreatableObject::Schedule,
            20 => NiagaraCreatableObject::TrendLog,
            _ => return Err(NiagaraObjectCreatorError::UnsupportedObjectType),
        };
        for property in &self.initial_property_ids {
            if !kind.accepts_initial_property(*property) {
                return Err(NiagaraObjectCreatorError::UnsupportedInitialProperty);
            }
        }
        Ok(kind)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraDynamicObjectWrite {
    pub object_type: u16,
    pub object_instance: u32,
    pub device_generation: u64,
    pub property_id: u32,
}

impl NiagaraDynamicObjectWrite {
    pub fn validate(&self) -> Result<NiagaraCreatableObject, NiagaraObjectCreatorError> {
        if self.object_instance > 4_194_302 {
            return Err(NiagaraObjectCreatorError::InvalidObjectInstance);
        }
        if self.device_generation == 0 {
            return Err(NiagaraObjectCreatorError::InvalidGeneration);
        }
        let kind = match self.object_type {
            6 => NiagaraCreatableObject::Calendar,
            17 => NiagaraCreatableObject::Schedule,
            20 => NiagaraCreatableObject::TrendLog,
            _ => return Err(NiagaraObjectCreatorError::UnsupportedObjectType),
        };
        if !kind.accepts_write_property(self.property_id) {
            return Err(NiagaraObjectCreatorError::UnsupportedWriteProperty);
        }
        Ok(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creator_property_tables_match_niagara_bytecode() {
        assert_eq!(NiagaraCreatableObject::Calendar.initial_properties(), &[77, 28, 23]);
        assert_eq!(NiagaraCreatableObject::Schedule.initial_properties(),
            &[77, 32, 123, 38, 54, 88, 81, 28, 85, 174]);
        assert_eq!(NiagaraCreatableObject::TrendLog.initial_properties(),
            &[77, 28, 133, 142, 143, 132, 134, 128, 127, 144, 137, 17, 35, 72]);
        assert_eq!(NiagaraCreatableObject::TrendLog.writable_properties().len(), 22);
    }

    #[test]
    fn create_request_rejects_unadvertised_initial_properties() {
        let valid = NiagaraDynamicObjectRequest {
            object_type: 17, object_instance: 42, device_generation: 3,
            initial_property_ids: vec![77, 123, 174],
        };
        assert_eq!(valid.validate(), Ok(NiagaraCreatableObject::Schedule));
        let invalid = NiagaraDynamicObjectRequest {
            initial_property_ids: vec![999], ..valid
        };
        assert_eq!(invalid.validate(), Err(NiagaraObjectCreatorError::UnsupportedInitialProperty));
    }

    #[test]
    fn write_and_delete_admission_is_protocol_specific() {
        let write = NiagaraDynamicObjectWrite {
            object_type: 6, object_instance: 4, device_generation: 1, property_id: 23,
        };
        assert_eq!(write.validate(), Ok(NiagaraCreatableObject::Calendar));
        let invalid = NiagaraDynamicObjectWrite { property_id: 131, ..write };
        assert_eq!(invalid.validate(), Err(NiagaraObjectCreatorError::UnsupportedWriteProperty));
        assert!(NiagaraCreatableObject::TrendLog.supports_delete());
    }
}
