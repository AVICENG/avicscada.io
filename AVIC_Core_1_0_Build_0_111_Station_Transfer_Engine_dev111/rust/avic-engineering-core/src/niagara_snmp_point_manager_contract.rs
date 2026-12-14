//! Native SNMP point-manager semantics recovered from Niagara SNMP JARs.
//! Java bytecode is behavioral evidence only; AVIC owns these Rust contracts.
//! Evidence: BSnmpPointManager$SnmpPointModel, BSnmpPointManager$SnmpPointLearn,
//! and BSnmpProxyExt.adjustFacets (confirmed no-op) from snmp-wb.jar/snmp-rt.jar.

use serde::{Deserialize, Serialize};

pub const SNMP_POINT_MANAGER_INCLUDE_TYPES: &[&str] = &[
    "control:ControlPoint",
    "driver:PointFolder",
    "snmp:SnmpTable",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnmpAccess {
    ReadOnly,
    ReadWrite,
    WriteOnly,
    NotAccessible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnmpObjectSyntax {
    TruthValue,
    Integer,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnmpPointType {
    BooleanPoint,
    BooleanWritable,
    NumericPoint,
    NumericWritable,
    StringPoint,
    StringWritable,
    EnumPoint,
    EnumWritable,
}

fn append_boolean(out: &mut Vec<SnmpPointType>, writable: bool) {
    if writable {
        out.extend([SnmpPointType::BooleanWritable, SnmpPointType::BooleanPoint]);
    } else {
        out.extend([SnmpPointType::BooleanPoint, SnmpPointType::BooleanWritable]);
    }
}
fn append_numeric(out: &mut Vec<SnmpPointType>, writable: bool) {
    if writable {
        out.extend([SnmpPointType::NumericWritable, SnmpPointType::NumericPoint]);
    } else {
        out.extend([SnmpPointType::NumericPoint, SnmpPointType::NumericWritable]);
    }
}
fn append_string(out: &mut Vec<SnmpPointType>, writable: bool) {
    if writable {
        out.extend([SnmpPointType::StringWritable, SnmpPointType::StringPoint]);
    } else {
        out.extend([SnmpPointType::StringPoint, SnmpPointType::StringWritable]);
    }
}
fn append_enum(out: &mut Vec<SnmpPointType>, writable: bool) {
    if writable {
        out.extend([SnmpPointType::EnumWritable, SnmpPointType::EnumPoint]);
    } else {
        out.extend([SnmpPointType::EnumPoint, SnmpPointType::EnumWritable]);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnmpMatchEvidence {
    pub target_is_control_point: bool,
    pub target_is_writable: bool,
    pub mib_element_is_accessible_value: bool,
    pub access: SnmpAccess,
}

pub fn snmp_learn_is_matchable(e: SnmpMatchEvidence) -> bool {
    e.target_is_control_point
        && e.mib_element_is_accessible_value
        && !(e.target_is_writable && e.access == SnmpAccess::ReadOnly)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnmpLearnEvidence {
    pub mib_element_is_accessible_value: bool,
    pub access: SnmpAccess,
    pub object_syntax: SnmpObjectSyntax,
    pub variable_type_is_numeric: bool,
    pub enum_ordinals: Vec<i32>,
}

/// Candidate order follows SnmpPointLearn.toTypes() and Niagara PointModel helpers.
pub fn snmp_learn_point_types(e: &SnmpLearnEvidence) -> Vec<SnmpPointType> {
    if !e.mib_element_is_accessible_value {
        return Vec::new();
    }
    let writable = e.access != SnmpAccess::ReadOnly;
    let mut out = Vec::new();
    match e.object_syntax {
        SnmpObjectSyntax::TruthValue => {
            append_boolean(&mut out, writable);
            append_numeric(&mut out, writable);
            append_string(&mut out, writable);
        }
        SnmpObjectSyntax::Integer if !e.enum_ordinals.is_empty() => {
            append_enum(&mut out, writable);
            if e.enum_ordinals.len() == 2 {
                append_boolean(&mut out, writable);
            }
            append_string(&mut out, writable);
        }
        SnmpObjectSyntax::Integer | SnmpObjectSyntax::Other if e.variable_type_is_numeric => {
            append_numeric(&mut out, writable);
            append_string(&mut out, writable);
            append_boolean(&mut out, writable);
            append_enum(&mut out, writable);
        }
        SnmpObjectSyntax::Integer | SnmpObjectSyntax::Other => {
            append_string(&mut out, writable);
            append_numeric(&mut out, writable);
            append_boolean(&mut out, writable);
            append_enum(&mut out, writable);
        }
    }
    out
}

/// SnmpPointModel.getNewTypes() adds Boolean, Numeric, String, Enum families,
/// each using the writable=true ordering.
pub fn snmp_point_manager_new_types() -> Vec<SnmpPointType> {
    let mut out = Vec::new();
    append_boolean(&mut out, true);
    append_numeric(&mut out, true);
    append_string(&mut out, true);
    append_enum(&mut out, true);
    out
}

/// SnmpPointLearn.isExisting() compares the complete MIB OID string.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnmpPointSourceKey {
    pub object_identifier: String,
}

impl SnmpPointSourceKey {
    pub fn validate(&self) -> bool {
        !self.object_identifier.trim().is_empty()
            && self.object_identifier.len() <= 512
            && self.object_identifier.starts_with('.')
            && self.object_identifier[1..]
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    }
    pub fn matches_existing(&self, existing_oid: &str) -> bool {
        self.object_identifier == existing_oid
    }
}

/// toRow() copies enum facets, adds Boolean tags only for a two-ordinal enum,
/// or copies constraints when a min facet exists. adjustFacets() is a no-op.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnmpLearnFacetEvidence {
    pub enum_ordinals: Vec<i32>,
    pub enum_tags: Vec<String>,
    pub constraint_has_min: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SnmpLearnFacetPlan {
    pub copy_enum_range: bool,
    pub boolean_tags: Option<(String, String)>,
    pub copy_constraints: bool,
    pub adjust_facets_is_identity: bool,
}
pub fn snmp_learn_facet_plan(
    e: &SnmpLearnFacetEvidence,
    selected_boolean_type: bool,
) -> SnmpLearnFacetPlan {
    let has_enum = !e.enum_ordinals.is_empty();
    let boolean_tags =
        if selected_boolean_type && e.enum_ordinals.len() == 2 && e.enum_tags.len() == 2 {
            Some((e.enum_tags[0].clone(), e.enum_tags[1].clone()))
        } else {
            None
        };
    SnmpLearnFacetPlan {
        copy_enum_range: has_enum,
        boolean_tags,
        copy_constraints: !has_enum && e.constraint_has_min,
        adjust_facets_is_identity: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_includes_control_points_folders_and_tables() {
        assert_eq!(
            SNMP_POINT_MANAGER_INCLUDE_TYPES,
            [
                "control:ControlPoint",
                "driver:PointFolder",
                "snmp:SnmpTable"
            ]
        );
    }

    #[test]
    fn matchability_requires_accessible_value_and_respects_read_only() {
        assert!(!snmp_learn_is_matchable(SnmpMatchEvidence {
            target_is_control_point: false,
            target_is_writable: false,
            mib_element_is_accessible_value: true,
            access: SnmpAccess::ReadWrite,
        }));
        assert!(!snmp_learn_is_matchable(SnmpMatchEvidence {
            target_is_control_point: true,
            target_is_writable: true,
            mib_element_is_accessible_value: true,
            access: SnmpAccess::ReadOnly,
        }));
        assert!(snmp_learn_is_matchable(SnmpMatchEvidence {
            target_is_control_point: true,
            target_is_writable: false,
            mib_element_is_accessible_value: true,
            access: SnmpAccess::ReadOnly,
        }));
    }

    #[test]
    fn truth_value_learn_order_matches_niagara_helpers() {
        let types = snmp_learn_point_types(&SnmpLearnEvidence {
            mib_element_is_accessible_value: true,
            access: SnmpAccess::ReadWrite,
            object_syntax: SnmpObjectSyntax::TruthValue,
            variable_type_is_numeric: false,
            enum_ordinals: vec![],
        });
        assert_eq!(
            types,
            [
                SnmpPointType::BooleanWritable,
                SnmpPointType::BooleanPoint,
                SnmpPointType::NumericWritable,
                SnmpPointType::NumericPoint,
                SnmpPointType::StringWritable,
                SnmpPointType::StringPoint,
            ]
        );
    }

    #[test]
    fn integer_enum_with_two_ordinals_also_offers_boolean() {
        let types = snmp_learn_point_types(&SnmpLearnEvidence {
            mib_element_is_accessible_value: true,
            access: SnmpAccess::ReadOnly,
            object_syntax: SnmpObjectSyntax::Integer,
            variable_type_is_numeric: true,
            enum_ordinals: vec![1, 2],
        });
        assert_eq!(
            types,
            [
                SnmpPointType::EnumPoint,
                SnmpPointType::EnumWritable,
                SnmpPointType::BooleanPoint,
                SnmpPointType::BooleanWritable,
                SnmpPointType::StringPoint,
                SnmpPointType::StringWritable,
            ]
        );
    }

    #[test]
    fn numeric_and_other_syntax_follow_niagara_candidate_order() {
        let types = snmp_learn_point_types(&SnmpLearnEvidence {
            mib_element_is_accessible_value: true,
            access: SnmpAccess::WriteOnly,
            object_syntax: SnmpObjectSyntax::Other,
            variable_type_is_numeric: true,
            enum_ordinals: vec![],
        });
        assert_eq!(
            types,
            [
                SnmpPointType::NumericWritable,
                SnmpPointType::NumericPoint,
                SnmpPointType::StringWritable,
                SnmpPointType::StringPoint,
                SnmpPointType::BooleanWritable,
                SnmpPointType::BooleanPoint,
                SnmpPointType::EnumWritable,
                SnmpPointType::EnumPoint,
            ]
        );
    }

    #[test]
    fn inaccessible_entries_offer_no_types_and_oid_is_exact_identity() {
        assert!(snmp_learn_point_types(&SnmpLearnEvidence {
            mib_element_is_accessible_value: false,
            access: SnmpAccess::ReadWrite,
            object_syntax: SnmpObjectSyntax::TruthValue,
            variable_type_is_numeric: false,
            enum_ordinals: vec![],
        })
        .is_empty());
        let key = SnmpPointSourceKey {
            object_identifier: ".1.3.6.1.2.1.1.5.0".into(),
        };
        assert!(key.validate());
        assert!(key.matches_existing(".1.3.6.1.2.1.1.5.0"));
        assert!(!key.matches_existing(".1.3.6.1.2.1.1.6.0"));
    }

    #[test]
    fn learn_facets_preserve_enum_boolean_tags_and_numeric_constraints() {
        let plan = snmp_learn_facet_plan(
            &SnmpLearnFacetEvidence {
                enum_ordinals: vec![1, 2],
                enum_tags: vec!["off".into(), "on".into()],
                constraint_has_min: false,
            },
            true,
        );
        assert_eq!(plan.boolean_tags, Some(("off".into(), "on".into())));
        assert!(plan.copy_enum_range && plan.adjust_facets_is_identity);
        let numeric = snmp_learn_facet_plan(
            &SnmpLearnFacetEvidence {
                enum_ordinals: vec![],
                enum_tags: vec![],
                constraint_has_min: true,
            },
            false,
        );
        assert!(numeric.copy_constraints);
    }
}
