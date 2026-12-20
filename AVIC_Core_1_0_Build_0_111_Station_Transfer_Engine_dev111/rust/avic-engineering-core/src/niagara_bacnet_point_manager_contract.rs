//! BACnet Point Manager behavior recovered from bacnet-wb.jar bytecode.
//! Niagara is the behavioral specification; these are AVIC-native Rust rules.
//! Evidence: BBacnetPointManager$Model, BacnetPointController, and PointLearn.

pub const BACNET_POINT_MANAGER_INCLUDE_TYPES: &[&str] =
    &["control:ControlPoint", "driver:PointFolder"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetPointKind {
    Boolean,
    Numeric,
    Enum,
    String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetPointAccess {
    ReadOnly,
    Writable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetPointCandidate {
    pub kind: BacnetPointKind,
    pub access: BacnetPointAccess,
}

fn append_kind(out: &mut Vec<BacnetPointCandidate>, kind: BacnetPointKind, writable: bool) {
    let (first, second) = if writable {
        (BacnetPointAccess::Writable, BacnetPointAccess::ReadOnly)
    } else {
        (BacnetPointAccess::ReadOnly, BacnetPointAccess::Writable)
    };
    out.push(BacnetPointCandidate {
        kind,
        access: first,
    });
    out.push(BacnetPointCandidate {
        kind,
        access: second,
    });
}

fn append_boolean(out: &mut Vec<BacnetPointCandidate>, writable: bool) {
    append_kind(out, BacnetPointKind::Boolean, writable);
}
fn append_numeric(out: &mut Vec<BacnetPointCandidate>, writable: bool) {
    append_kind(out, BacnetPointKind::Numeric, writable);
}
fn append_enum(out: &mut Vec<BacnetPointCandidate>, writable: bool) {
    append_kind(out, BacnetPointKind::Enum, writable);
}
fn append_string(out: &mut Vec<BacnetPointCandidate>, writable: bool) {
    append_kind(out, BacnetPointKind::String, writable);
}

fn append_read_only_string(out: &mut Vec<BacnetPointCandidate>) {
    out.push(BacnetPointCandidate {
        kind: BacnetPointKind::String,
        access: BacnetPointAccess::ReadOnly,
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacnetPointLearnEvidence {
    pub object_type: u16,
    pub property_id: u32,
    /// Niagara treats an absent/empty array index as -1; array elements are
    /// eligible for typed candidates only when the parsed index is > 0.
    pub array_index: Option<i32>,
    /// ASN type obtained from PropertyInfo, or inferred from the learned value.
    pub asn_type: Option<i32>,
    pub property_type: Option<&'static str>,
}

/// Candidate ordering and writable/read-only pairing mirror PointLearn.toTypes
/// and addBoolean/Numeric/Enum/StringTypes. Unsupported ASN values fall back
/// to the read-only String point just as the Java switch does.
pub fn bacnet_point_learn_types(e: BacnetPointLearnEvidence) -> Vec<BacnetPointCandidate> {
    let mut out = Vec::new();
    let writable_object = matches!(e.object_type, 1 | 4 | 14);
    match e.asn_type {
        Some(0) | Some(-1) | Some(-3) => return out,
        Some(-2) => {
            if e.array_index.unwrap_or(-1) <= 0 {
                return out;
            }
            match e.object_type {
                1 | 2 => {
                    append_numeric(&mut out, true);
                    append_boolean(&mut out, true);
                    append_enum(&mut out, true);
                }
                4 | 5 => {
                    append_boolean(&mut out, true);
                    append_enum(&mut out, true);
                    append_numeric(&mut out, true);
                }
                14 | 19 => {
                    append_enum(&mut out, true);
                    append_numeric(&mut out, true);
                    append_boolean(&mut out, true);
                }
                _ => {
                    append_numeric(&mut out, false);
                    append_boolean(&mut out, false);
                    append_enum(&mut out, false);
                }
            }
        }
        Some(1) => append_boolean(&mut out, writable_object),
        Some(2 | 3) => {
            append_enum(&mut out, writable_object);
            append_boolean(&mut out, writable_object);
        }
        Some(4 | 5) => append_numeric(&mut out, writable_object),
        Some(6 | 7 | 8 | 10 | 11 | 12) => {}
        Some(9) => {
            if e.property_type == Some("bacnet:BacnetBinaryPv") {
                append_boolean(&mut out, writable_object);
            }
            append_enum(&mut out, writable_object);
        }
        // ASN -4/-5/-6 and unknown values reach the Java switch default.
        _ => {}
    }
    if e.asn_type == Some(-2) {
        // Niagara array-element Learn offers the writable/read-only String pair.
        append_string(&mut out, false);
    } else {
        // Scalar fallback is read-only; never offer a writable String proxy
        // for an unsupported or read-only BACnet property.
        append_read_only_string(&mut out);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacnetPointSourceIdentity {
    pub object_type: u16,
    pub object_instance: u32,
    pub property_identifier: String,
    /// -1 means the complete property, matching Niagara's empty-index rule.
    pub array_index: i32,
}

impl BacnetPointSourceIdentity {
    pub fn validate(&self) -> bool {
        self.object_type <= 1023
            && self.object_instance <= 4_194_303
            && !self.property_identifier.trim().is_empty()
            && self.property_identifier.len() <= 128
            && self.array_index >= -1
    }

    pub fn matches_existing(&self, existing: &Self) -> bool {
        self == existing
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetProxyExtension {
    Boolean,
    Numeric,
    Enum,
    String,
}

pub fn bacnet_proxy_extension_for_point(kind: BacnetPointKind) -> BacnetProxyExtension {
    match kind {
        BacnetPointKind::Boolean => BacnetProxyExtension::Boolean,
        BacnetPointKind::Numeric => BacnetProxyExtension::Numeric,
        BacnetPointKind::Enum => BacnetProxyExtension::Enum,
        BacnetPointKind::String => BacnetProxyExtension::String,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(asn_type: i32, object_type: u16) -> BacnetPointLearnEvidence {
        BacnetPointLearnEvidence {
            object_type,
            property_id: 85,
            array_index: None,
            asn_type: Some(asn_type),
            property_type: None,
        }
    }

    #[test]
    fn manager_includes_control_points_and_point_folders() {
        assert_eq!(
            BACNET_POINT_MANAGER_INCLUDE_TYPES,
            ["control:ControlPoint", "driver:PointFolder"]
        );
    }

    #[test]
    fn scalar_asn_mapping_preserves_niagara_candidate_order() {
        let boolean = bacnet_point_learn_types(evidence(1, 0));
        assert_eq!(
            boolean,
            [
                BacnetPointCandidate {
                    kind: BacnetPointKind::Boolean,
                    access: BacnetPointAccess::ReadOnly
                },
                BacnetPointCandidate {
                    kind: BacnetPointKind::Boolean,
                    access: BacnetPointAccess::Writable
                },
                BacnetPointCandidate {
                    kind: BacnetPointKind::String,
                    access: BacnetPointAccess::ReadOnly
                },
            ]
        );
        let real = bacnet_point_learn_types(evidence(4, 1));
        assert_eq!(real[0].kind, BacnetPointKind::Numeric);
        assert_eq!(real[0].access, BacnetPointAccess::Writable);
        assert_eq!(real.last().unwrap().kind, BacnetPointKind::String);
    }

    #[test]
    fn binary_present_value_property_adds_boolean_before_enum() {
        let mut e = evidence(9, 4);
        e.property_type = Some("bacnet:BacnetBinaryPv");
        let types = bacnet_point_learn_types(e);
        assert_eq!(types[0].kind, BacnetPointKind::Boolean);
        assert_eq!(types[2].kind, BacnetPointKind::Enum);
    }

    #[test]
    fn array_property_candidates_depend_on_object_type_and_positive_index() {
        let mut e = evidence(-2, 1);
        assert!(bacnet_point_learn_types(e).is_empty());
        e.array_index = Some(1);
        let types = bacnet_point_learn_types(e);
        assert_eq!(
            types[0],
            BacnetPointCandidate {
                kind: BacnetPointKind::Numeric,
                access: BacnetPointAccess::Writable
            }
        );
        assert_eq!(
            types[6],
            BacnetPointCandidate {
                kind: BacnetPointKind::String,
                access: BacnetPointAccess::ReadOnly
            }
        );
        assert_eq!(types[7].access, BacnetPointAccess::Writable);
        let mut read_only = evidence(-2, 3);
        read_only.array_index = Some(2);
        assert_eq!(
            bacnet_point_learn_types(read_only)[0].access,
            BacnetPointAccess::ReadOnly
        );
    }

    #[test]
    fn unsupported_and_null_asn_values_are_not_fabricated() {
        assert!(bacnet_point_learn_types(evidence(0, 0)).is_empty());
        assert!(bacnet_point_learn_types(evidence(-1, 0)).is_empty());
        assert_eq!(
            bacnet_point_learn_types(evidence(99, 0))[0].kind,
            BacnetPointKind::String
        );
        let fallback = bacnet_point_learn_types(evidence(99, 0));
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].kind, BacnetPointKind::String);
        assert_eq!(fallback[0].access, BacnetPointAccess::ReadOnly);
    }

    #[test]
    fn existing_point_identity_requires_object_property_and_array_index_match() {
        let source = BacnetPointSourceIdentity {
            object_type: 0,
            object_instance: 17,
            property_identifier: "presentValue".into(),
            array_index: -1,
        };
        assert!(source.validate());
        assert!(source.matches_existing(&source));
        let mut different = source.clone();
        different.array_index = 0;
        assert!(!source.matches_existing(&different));
    }

    #[test]
    fn point_kind_selects_matching_bacnet_proxy_extension() {
        assert_eq!(
            bacnet_proxy_extension_for_point(BacnetPointKind::Numeric),
            BacnetProxyExtension::Numeric
        );
        assert_eq!(
            bacnet_proxy_extension_for_point(BacnetPointKind::String),
            BacnetProxyExtension::String
        );
    }
}
