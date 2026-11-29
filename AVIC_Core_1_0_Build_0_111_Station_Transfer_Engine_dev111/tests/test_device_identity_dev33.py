from avic_core.network.identity import (DeviceIdentityResolver, IdentityConfidence,
                                        VendorRecord, VendorRegistry)


def test_bacnet_vendor_id_resolves_trend_manufacturer_without_guessing_model():
    identity = DeviceIdentityResolver().resolve(protocol="bacnet/ip", vendor_id=91)
    assert identity.manufacturer == "Trend Control Systems"
    assert identity.manufacturer_source == "bacnet/ip.vendor_id:91"
    assert identity.model is None
    assert identity.confidence == IdentityConfidence.CONFIRMED


def test_model_is_only_set_when_reported_by_device():
    resolver = DeviceIdentityResolver()
    unknown = resolver.resolve(protocol="modbus/tcp", vendor_id=91)
    assert unknown.manufacturer is None  # BACnet IDs are not reused for Modbus.
    assert unknown.model is None
    reported = resolver.resolve(protocol="bacnet/ip", vendor_id=91,
                                model_name="IQ3")
    assert reported.model == "IQ3"
    assert reported.model_source == "bacnet/ip.model_name"


def test_registry_is_protocol_scoped_and_extensible():
    registry = VendorRegistry([VendorRecord("Example", "modbus", "0x1234")])
    resolver = DeviceIdentityResolver(registry)
    assert resolver.resolve(protocol="modbus/tcp", vendor_id="0x1234").manufacturer == "Example"
    assert resolver.resolve(protocol="bacnet/ip", vendor_id="0x1234").manufacturer is None


def test_mac_is_recorded_as_evidence_but_does_not_guess_vendor_or_model():
    identity = DeviceIdentityResolver().resolve(protocol="modbus/tcp",
                                                mac_address="00-10-70-03-05-B2")
    assert identity.manufacturer is None
    assert identity.model is None
    assert any(e.field == "mac_address" for e in identity.evidence)


def test_empty_vendor_registry_does_not_reintroduce_default_vendor_mapping():
    identity = DeviceIdentityResolver(VendorRegistry([])).resolve(
        protocol="bacnet/ip", vendor_id=91
    )
    assert identity.manufacturer is None
    assert identity.manufacturer_confidence == IdentityConfidence.UNKNOWN


def test_manufacturer_and_model_confidence_are_independent():
    identity = DeviceIdentityResolver().resolve(
        protocol="bacnet/ip", vendor_id=91
    )
    assert identity.manufacturer_confidence == IdentityConfidence.CONFIRMED
    assert identity.model_confidence == IdentityConfidence.UNKNOWN
    assert identity.model is None


def test_oui_identifies_network_interface_not_device_manufacturer():
    from avic_core.network.identity import OuiRecord, OuiRegistry

    resolver = DeviceIdentityResolver(
        VendorRegistry([]),
        OuiRegistry([OuiRecord("Example Network Interface Vendor", "001A2B", "test-oui")]),
    )
    identity = resolver.resolve(
        protocol="modbus/tcp", mac_address="00-1A-2B-03-05-B2"
    )
    assert identity.manufacturer is None
    assert identity.manufacturer_source is None
    assert identity.manufacturer_confidence == IdentityConfidence.UNKNOWN
    assert identity.model is None
    assert identity.model_confidence == IdentityConfidence.UNKNOWN
    assert identity.confidence == IdentityConfidence.UNKNOWN
    assert any(
        item.field == "network_interface_vendor"
        and item.value == "Example Network Interface Vendor"
        and item.confidence == IdentityConfidence.INFERRED
        for item in identity.evidence
    )


def test_protocol_vendor_id_has_precedence_over_oui_but_preserves_oui_evidence():
    from avic_core.network.identity import OuiRecord, OuiRegistry

    resolver = DeviceIdentityResolver(
        VendorRegistry(),
        OuiRegistry([OuiRecord("NIC Vendor", "001A2B", "test-oui")]),
    )
    identity = resolver.resolve(
        protocol="bacnet/ip", vendor_id=91, mac_address="00:1A:2B:03:05:B2"
    )
    assert identity.manufacturer == "Trend Control Systems"
    assert identity.manufacturer_confidence == IdentityConfidence.CONFIRMED
    assert any(
        item.field == "network_interface_vendor" and item.value == "NIC Vendor"
        and item.confidence == IdentityConfidence.INFERRED
        for item in identity.evidence
    )


def test_oui_registry_prefers_longest_registered_prefix_and_rejects_conflicts():
    import pytest
    from avic_core.network.identity import OuiRecord, OuiRegistry

    registry = OuiRegistry([
        OuiRecord("Broad Vendor", "001A2B", "test-oui"),
        OuiRecord("Specific Vendor", "001A2BC", "test-oui"),
    ])
    assert registry.resolve("00:1A:2B:C3:04:05").name == "Specific Vendor"
    with pytest.raises(ValueError, match="conflicting OUI"):
        registry.register(OuiRecord("Other Vendor", "001A2B", "test-oui"))


def test_invalid_mac_does_not_create_oui_identity():
    from avic_core.network.identity import OuiRecord, OuiRegistry

    resolver = DeviceIdentityResolver(
        VendorRegistry([]),
        OuiRegistry([OuiRecord("Example Vendor", "001A2B", "test-oui")]),
    )
    identity = resolver.resolve(protocol="modbus/tcp", mac_address="not-a-mac")
    assert identity.manufacturer is None
    assert identity.model is None


def test_oui_registry_rejects_non_hex_prefix_instead_of_sanitizing_it():
    import pytest
    from avic_core.network.identity import OuiRecord, OuiRegistry

    with pytest.raises(ValueError, match="valid 24/28/36-bit prefix"):
        OuiRegistry([OuiRecord("Invalid Vendor", "ZZ:00:1A:2B", "test-oui")])


def test_mac_with_non_separator_characters_is_not_normalized_into_identity():
    from avic_core.network.identity import OuiRecord, OuiRegistry

    resolver = DeviceIdentityResolver(
        VendorRegistry([]),
        OuiRegistry([OuiRecord("Example Vendor", "001A2B", "test-oui")]),
    )
    identity = resolver.resolve(
        protocol="modbus/tcp", mac_address="XX00:1A:2B:03:05:B2"
    )
    assert identity.manufacturer is None
    assert not any(item.field == "mac_address" for item in identity.evidence)


def test_identity_payload_keeps_field_sources_and_confidence_separate():
    identity = DeviceIdentityResolver().resolve(
        protocol="bacnet/ip", vendor_id=91, model_name="IQ3"
    )
    payload = identity.to_dict()
    assert payload["manufacturer_source"] == "bacnet/ip.vendor_id:91"
    assert payload["model_source"] == "bacnet/ip.model_name"
    assert payload["manufacturer_confidence"] == "confirmed"
    assert payload["model_confidence"] == "confirmed"
    assert payload["evidence"][0]["field"] == "manufacturer"


def test_protocol_family_aliases_do_not_truncate_unrelated_protocol_names():
    registry = VendorRegistry([
        VendorRecord("OPC UA Vendor", "opc-ua", "vendor-7"),
        VendorRecord("Modbus Vendor", "modbus", "vendor-7"),
    ])
    resolver = DeviceIdentityResolver(registry)
    opc = resolver.resolve(protocol="opc-ua", vendor_id="vendor-7")
    modbus = resolver.resolve(protocol="modbus/tcp", vendor_id="vendor-7")
    assert opc.manufacturer == "OPC UA Vendor"
    assert modbus.manufacturer == "Modbus Vendor"


def test_oui_does_not_attribute_locally_administered_or_multicast_mac_addresses():
    from avic_core.network.identity import OuiRecord, OuiRegistry

    resolver = DeviceIdentityResolver(
        VendorRegistry([]),
        OuiRegistry([OuiRecord("Example Vendor", "001A2B", "test-oui")]),
    )
    for mac in ("02:1A:2B:03:05:B2", "01:1A:2B:03:05:B2"):
        identity = resolver.resolve(protocol="modbus/tcp", mac_address=mac)
        assert identity.manufacturer is None
        assert identity.manufacturer_confidence == IdentityConfidence.UNKNOWN
        assert not any(
            item.field in {"manufacturer", "network_interface_vendor"}
            for item in identity.evidence
        )


def test_oui_still_resolves_globally_administered_unicast_mac():
    from avic_core.network.identity import OuiRecord, OuiRegistry

    resolver = DeviceIdentityResolver(
        VendorRegistry([]),
        OuiRegistry([OuiRecord("Example Vendor", "001A2B", "test-oui")]),
    )
    identity = resolver.resolve(
        protocol="modbus/tcp", mac_address="00:1A:2B:03:05:B2"
    )
    assert identity.manufacturer is None
    assert identity.manufacturer_confidence == IdentityConfidence.UNKNOWN
    assert any(
        item.field == "network_interface_vendor"
        and item.value == "Example Vendor"
        and item.confidence == IdentityConfidence.INFERRED
        for item in identity.evidence
    )


def test_modbus_product_code_is_not_promoted_to_model():
    identity = DeviceIdentityResolver().resolve(
        protocol="modbus/tcp",
        vendor_name="Example Controls",
        product_code="EC-100",
        firmware_revision="2.4",
    )
    assert identity.manufacturer == "Example Controls"
    assert identity.model is None
    assert identity.model_confidence == IdentityConfidence.UNKNOWN
    assert identity.product_code == "EC-100"
    assert identity.product_code_source == "modbus/tcp.product_code"
    assert identity.product_code_confidence == IdentityConfidence.CONFIRMED
    assert any(item.field == "product_code" for item in identity.evidence)
