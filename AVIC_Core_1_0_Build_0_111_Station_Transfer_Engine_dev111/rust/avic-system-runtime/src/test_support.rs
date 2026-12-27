//! Shared test fixtures for the BACnet Station Runtime.

/// Construct a complete Niagara-compatible BACnet ProxyExt for runtime tests.
pub(crate) fn bacnet_proxy_ext(
    device_instance: u32,
    object_type: u32,
    object_instance: u32,
    property_id: u32,
    array_index: Option<u32>,
    write_priority: u8,
) -> avic_engineering_core::station_model::BacnetProxyExt {
    avic_engineering_core::station_model::BacnetProxyExt {
        device_instance,
        object_type,
        object_instance,
        property_id,
        array_index,
        write_priority,
        enabled: true,
        tuning_policy_name: None,
        asn_type: None,
        facets: None,
        device_facets: None,
        conversion: None,
        description: None,
        niagara_type: None,
        property_name: None,
    }
}
