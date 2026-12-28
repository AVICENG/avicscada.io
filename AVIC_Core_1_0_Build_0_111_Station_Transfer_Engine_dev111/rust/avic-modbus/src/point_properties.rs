//! Niagara Modbus point property editors and persistence conversion.
//!
//! FlexAddress keeps Niagara's format:value representation. Editor changes
//! are parsed and validated as a complete point request before Station saves
//! the replacement ProxyExt configuration.

use crate::address::{AddressError, FlexAddress};
use crate::enums::{AddressFormat, DataType, RegisterKind};
use crate::point_manager::{ManagedPointKind, PointCreateRequest, PointManagerError, PointManagerKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointPropertyDraft {
    pub station_point_id: u64,
    pub proxy_id: u64,
    pub manager: PointManagerKind,
    pub kind: ManagedPointKind,
    pub address_format: AddressFormat,
    pub address_text: String,
    pub register_kind: RegisterKind,
    pub data_type: DataType,
    pub bit_offset: Option<u8>,
    pub number_registers: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointPropertyError {
    Address(AddressError),
    Point(PointManagerError),
}

impl From<AddressError> for PointPropertyError {
    fn from(value: AddressError) -> Self { Self::Address(value) }
}
impl From<PointManagerError> for PointPropertyError {
    fn from(value: PointManagerError) -> Self { Self::Point(value) }
}

impl PointPropertyDraft {
    /// Load the Niagara property model into the same editable fields exposed
    /// by the HTML5 property sheet.
    pub fn load(request: &PointCreateRequest, manager: PointManagerKind) -> Self {
        Self {
            station_point_id: request.station_point_id,
            proxy_id: request.proxy_id,
            manager,
            kind: request.kind,
            address_format: request.address.format(),
            address_text: request.address.address().to_owned(),
            register_kind: request.register_kind,
            data_type: request.data_type,
            bit_offset: request.bit_offset,
            number_registers: request.number_registers,
        }
    }

    /// Niagara toDisplayString()/toEditor() equivalent: preserve the format
    /// tag and original address text instead of silently converting formats.
    pub fn display_string(&self) -> String {
        FlexAddress::new(self.address_format, self.address_text.clone()).flex_string()
    }

    pub fn parse_display_string(value: &str) -> Result<(AddressFormat, String), PointPropertyError> {
        let address = FlexAddress::parse_flex(value)?;
        Ok((address.format(), address.address().to_owned()))
    }

    /// Build and validate the complete replacement request. No Station state
    /// changes here; the caller commits only after this returns successfully.
    pub fn save_request(&self) -> Result<PointCreateRequest, PointPropertyError> {
        let address = FlexAddress::new(self.address_format, self.address_text.clone());
        let request = PointCreateRequest {
            station_point_id: self.station_point_id,
            proxy_id: self.proxy_id,
            kind: self.kind,
            address,
            register_kind: self.register_kind,
            data_type: self.data_type,
            bit_offset: self.bit_offset,
            number_registers: self.number_registers,
        };
        request.plan(self.manager)?;
        Ok(request)
    }

    /// Address editor path follows Niagara setAddressFromString() semantics,
    /// including format-specific padding and Modbus reference-range checks.
    pub fn set_address_from_editor(&mut self, value: &str) -> Result<(), PointPropertyError> {
        let mut address = FlexAddress::new(self.address_format, self.address_text.clone());
        address.set_address_from_string(value)?;
        self.address_text = address.address().to_owned();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numeric_request() -> PointCreateRequest {
        PointCreateRequest {
            station_point_id: 41,
            proxy_id: 51,
            kind: ManagedPointKind::Numeric,
            address: FlexAddress::new(AddressFormat::Modbus, "40001"),
            register_kind: RegisterKind::HoldingRegister,
            data_type: DataType::Float,
            bit_offset: None,
            number_registers: None,
        }
    }

    #[test]
    fn property_roundtrip_preserves_flex_address_and_point_identity() {
        let request = numeric_request();
        let draft = PointPropertyDraft::load(&request, PointManagerKind::Client);
        assert_eq!(draft.display_string(), "modbus:40001");
        assert_eq!(draft.save_request().unwrap(), request);
    }

    #[test]
    fn address_editor_keeps_niagara_format_padding_and_range_rules() {
        let mut draft = PointPropertyDraft::load(&numeric_request(), PointManagerKind::Client);
        draft.set_address_from_editor("40002").unwrap();
        assert_eq!(draft.display_string(), "modbus:40002");
        assert!(draft.set_address_from_editor("25000").is_err());
    }

    #[test]
    fn serialized_address_editor_parses_format_and_text_separately() {
        assert_eq!(
            PointPropertyDraft::parse_display_string("hex:00af").unwrap(),
            (AddressFormat::Hex, "00af".into())
        );
        assert!(PointPropertyDraft::parse_display_string("unknown:1").is_err());
    }

    #[test]
    fn save_rejects_register_family_mismatch_before_station_commit() {
        let mut request = numeric_request();
        // Keep the address family valid so the test reaches the point-kind
        // validation branch instead of failing earlier on address mismatch.
        request.address = FlexAddress::new(AddressFormat::Modbus, "00001");
        request.register_kind = RegisterKind::DiscreteCoil;
        let draft = PointPropertyDraft::load(&request, PointManagerKind::Client);
        assert!(matches!(
            draft.save_request(),
            Err(PointPropertyError::Point(PointManagerError::PointRegisterMismatch(ManagedPointKind::Numeric)))
        ));
    }

    #[test]
    fn register_bit_editor_requires_valid_bit_offset() {
        let mut draft = PointPropertyDraft::load(&numeric_request(), PointManagerKind::Client);
        draft.kind = ManagedPointKind::RegisterBit;
        draft.bit_offset = Some(16);
        assert!(matches!(
            draft.save_request(),
            Err(PointPropertyError::Point(PointManagerError::BitOffsetOutOfRange(16)))
        ));
    }

    #[test]
    fn server_point_editor_rejects_client_only_types() {
        let mut draft = PointPropertyDraft::load(&numeric_request(), PointManagerKind::Server);
        draft.kind = ManagedPointKind::String;
        draft.number_registers = Some(4);
        assert!(matches!(
            draft.save_request(),
            Err(PointPropertyError::Point(PointManagerError::UnsupportedPointKindForManager(ManagedPointKind::String)))
        ));
    }
}
