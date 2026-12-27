//! Shared structural decoder for BACnet CreateObject Creator initial values.
//!
//! The application-tag codec remains lossless. This layer turns its flat
//! OpeningTag/ClosingTag stream into a bounded tree while preserving every
//! context primitive and application value. Creator-specific code interprets
//! the resulting tree; this module never guesses property semantics.

use crate::bacnet_application_value::{
    decode_application_values_with_limits, BacnetApplicationValue,
    BacnetApplicationValueDecodeError,
};
use std::collections::{BTreeMap, BTreeSet};

pub const BACNET_CREATOR_MAX_PROPERTIES: usize = 64;
pub const BACNET_CREATOR_MAX_NODES: usize = 4096;
pub const BACNET_CREATOR_MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum BacnetCreatorNode {
    Value(BacnetApplicationValue),
    Constructed {
        tag_number: u32,
        children: Vec<BacnetCreatorNode>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BacnetCreatorInitialProperty {
    pub property_id: u32,
    pub value: BacnetCreatorNode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacnetCreatorDecodeError {
    EmptyPropertySet,
    TooManyProperties,
    DuplicateProperty,
    PropertyNotAllowed,
    MissingRequiredProperty,
    InvalidTagNesting,
    MismatchedClosingTag,
    UnclosedConstructedValue,
    TooManyNodes,
    NestingTooDeep,
    InvalidPropertyShape,
    ApplicationValue(BacnetApplicationValueDecodeError),
}

impl From<BacnetApplicationValueDecodeError> for BacnetCreatorDecodeError {
    fn from(value: BacnetApplicationValueDecodeError) -> Self {
        Self::ApplicationValue(value)
    }
}

struct Parser {
    values: Vec<BacnetApplicationValue>,
    cursor: usize,
    nodes: usize,
}

impl Parser {
    fn parse_sequence(
        &mut self,
        expected_close: Option<u32>,
        depth: usize,
    ) -> Result<Vec<BacnetCreatorNode>, BacnetCreatorDecodeError> {
        if depth > BACNET_CREATOR_MAX_DEPTH {
            return Err(BacnetCreatorDecodeError::NestingTooDeep);
        }
        let mut result = Vec::new();
        while let Some(value) = self.values.get(self.cursor).cloned() {
            match value {
                BacnetApplicationValue::ClosingTag(tag) => {
                    let Some(expected) = expected_close else {
                        return Err(BacnetCreatorDecodeError::InvalidTagNesting);
                    };
                    if tag != expected {
                        return Err(BacnetCreatorDecodeError::MismatchedClosingTag);
                    }
                    self.cursor += 1;
                    return Ok(result);
                }
                BacnetApplicationValue::OpeningTag(tag) => {
                    self.cursor += 1;
                    let children = self.parse_sequence(Some(tag), depth + 1)?;
                    self.push_node()?;
                    result.push(BacnetCreatorNode::Constructed {
                        tag_number: tag,
                        children,
                    });
                }
                primitive => {
                    self.cursor += 1;
                    self.push_node()?;
                    result.push(BacnetCreatorNode::Value(primitive));
                }
            }
        }
        if expected_close.is_some() {
            return Err(BacnetCreatorDecodeError::UnclosedConstructedValue);
        }
        Ok(result)
    }

    fn push_node(&mut self) -> Result<(), BacnetCreatorDecodeError> {
        self.nodes += 1;
        if self.nodes > BACNET_CREATOR_MAX_NODES {
            return Err(BacnetCreatorDecodeError::TooManyNodes);
        }
        Ok(())
    }
}

/// Convert the lossless flat tag stream into a nested Creator value.
/// Context tag numbers and order are retained exactly.
pub fn decode_creator_values(
    values: &[BacnetApplicationValue],
) -> Result<BacnetCreatorNode, BacnetCreatorDecodeError> {
    if values.is_empty() {
        return Err(BacnetCreatorDecodeError::ApplicationValue(
            BacnetApplicationValueDecodeError::EmptyInput,
        ));
    }
    let mut parser = Parser {
        values: values.to_vec(),
        cursor: 0,
        nodes: 0,
    };
    let children = parser.parse_sequence(None, 0)?;
    if parser.cursor != parser.values.len() {
        return Err(BacnetCreatorDecodeError::InvalidTagNesting);
    }
    if children.len() == 1 {
        children
            .into_iter()
            .next()
            .ok_or(BacnetCreatorDecodeError::InvalidPropertyShape)
    } else {
        Ok(BacnetCreatorNode::Constructed {
            tag_number: u32::MAX,
            children,
        })
    }
}

pub fn decode_creator_value(bytes: &[u8]) -> Result<BacnetCreatorNode, BacnetCreatorDecodeError> {
    let values = decode_application_values_with_limits(
        bytes,
        65_536,
        BACNET_CREATOR_MAX_NODES,
    )?;
    decode_creator_values(&values)
}

/// Validate the initial-property envelope before any Creator interprets it.
/// The property payloads are decoded independently, so each property must
/// contain one complete value and cannot borrow closing tags from its sibling.
pub fn decode_creator_initial_properties(
    encoded: &[(u32, Vec<u8>)],
    allowed: &[u32],
    required: &[u32],
) -> Result<BTreeMap<u32, BacnetCreatorNode>, BacnetCreatorDecodeError> {
    if encoded.is_empty() {
        return Err(BacnetCreatorDecodeError::EmptyPropertySet);
    }
    if encoded.len() > BACNET_CREATOR_MAX_PROPERTIES {
        return Err(BacnetCreatorDecodeError::TooManyProperties);
    }
    let allowed: BTreeSet<u32> = allowed.iter().copied().collect();
    let mut result = BTreeMap::new();
    for (property_id, bytes) in encoded {
        if !allowed.contains(property_id) {
            return Err(BacnetCreatorDecodeError::PropertyNotAllowed);
        }
        if result.contains_key(property_id) {
            return Err(BacnetCreatorDecodeError::DuplicateProperty);
        }
        let value = decode_creator_value(bytes)?;
        result.insert(*property_id, value);
    }
    if required.iter().any(|id| !result.contains_key(id)) {
        return Err(BacnetCreatorDecodeError::MissingRequiredProperty);
    }
    Ok(result)
}

impl BacnetCreatorNode {
    pub fn as_primitive(&self) -> Result<&BacnetApplicationValue, BacnetCreatorDecodeError> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Constructed { .. } => Err(BacnetCreatorDecodeError::InvalidPropertyShape),
        }
    }

    pub fn as_constructed(
        &self,
        tag_number: u32,
    ) -> Result<&[BacnetCreatorNode], BacnetCreatorDecodeError> {
        match self {
            Self::Constructed {
                tag_number: actual,
                children,
            } if *actual == tag_number => Ok(children),
            Self::Constructed {
                tag_number: u32::MAX,
                children,
            } if tag_number == u32::MAX => Ok(children),
            _ => Err(BacnetCreatorDecodeError::InvalidPropertyShape),
        }
    }

    pub fn context_primitive(&self, tag_number: u32) -> Result<&[u8], BacnetCreatorDecodeError> {
        match self.as_primitive()? {
            BacnetApplicationValue::ContextPrimitive {
                tag_number: actual,
                bytes,
            } if *actual == tag_number => Ok(bytes),
            _ => Err(BacnetCreatorDecodeError::InvalidPropertyShape),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unbalanced_constructed_tags() {
        // Context opening tag 0, followed by application Null, without close.
        let encoded = [0x0e, 0x00];
        assert_eq!(
            decode_creator_value(&encoded),
            Err(BacnetCreatorDecodeError::UnclosedConstructedValue)
        );
    }

    #[test]
    fn rejects_unexpected_closing_tag() {
        let encoded = [0x0f];
        assert_eq!(
            decode_creator_value(&encoded),
            Err(BacnetCreatorDecodeError::InvalidTagNesting)
        );
    }

    #[test]
    fn schedule_creator_accepts_more_than_256_weekly_wire_tags() {
        let mut encoded = Vec::new();
        for _day in 0..7 {
            encoded.push(0x0e);
            for index in 0..48u8 {
                encoded.extend_from_slice(&[
                    0xb4,
                    index / 2,
                    (index % 2) * 30,
                    0,
                    0,
                    0x11,
                ]);
            }
            encoded.push(0x0f);
        }
        let decoded = decode_creator_value(&encoded).unwrap();
        let days = decoded.as_constructed(u32::MAX).unwrap();
        assert_eq!(days.len(), 7);
        assert!(days.iter().all(|day| {
            matches!(day, BacnetCreatorNode::Constructed { tag_number: 0, children }
                if children.len() == 96)
        }));
    }

    #[test]
    fn property_contract_rejects_duplicate_and_unknown_properties() {
        let bytes = vec![0x00];
        assert_eq!(
            decode_creator_initial_properties(
                &[(77, bytes.clone()), (77, bytes.clone())],
                &[77],
                &[77]
            ),
            Err(BacnetCreatorDecodeError::DuplicateProperty)
        );
        assert_eq!(
            decode_creator_initial_properties(&[(999, bytes)], &[77], &[77]),
            Err(BacnetCreatorDecodeError::PropertyNotAllowed)
        );
    }
}
