//! Versioned, serializable Niagara security configuration document.
//!
//! This is the persistence boundary DTO for the canonical engineering snapshot.
//! It contains no browser-supplied identity or effective permission claims.
//! Call `validate` after loading and before committing this document.
use serde::{Deserialize, Serialize};

use crate::niagara_permissions::{
    CategoryBuildError, CategoryCatalog, CategoryDefinition, NiagaraPolicyBuildError,
    NiagaraPermissionPolicy, NiagaraRoleGrant,
};
use crate::object_slot_security::{
    ObjectCatalogBuildError, ObjectSecurityDescriptor, ObjectSlotSecurityCatalog,
};

pub const NIAGARA_SECURITY_SCHEMA_VERSION: u16 = 1;
pub const MAX_NIAGARA_SECURITY_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NiagaraSecurityDocument {
    pub schema_version: u16,
    pub categories: Vec<CategoryDefinition>,
    pub role_grants: Vec<NiagaraRoleGrant>,
    pub objects: Vec<ObjectSecurityDescriptor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NiagaraSecurityDocumentError {
    UnsupportedSchema,
    EmptyCategorySet,
    TooLarge,
    InvalidEncoding,
    Category(CategoryBuildError),
    Policy(NiagaraPolicyBuildError),
    ObjectCatalog(ObjectCatalogBuildError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedNiagaraSecurity {
    pub categories: CategoryCatalog,
    pub policy: NiagaraPermissionPolicy,
    pub objects: ObjectSlotSecurityCatalog,
}

impl NiagaraSecurityDocument {
    /// Validate every reference before this document is admitted to a trusted
    /// engineering snapshot. Unknown categories, malformed hierarchies,
    /// duplicate objects, and missing slot metadata all fail closed.
    pub fn validate(&self) -> Result<ValidatedNiagaraSecurity, NiagaraSecurityDocumentError> {
        if self.schema_version != NIAGARA_SECURITY_SCHEMA_VERSION {
            return Err(NiagaraSecurityDocumentError::UnsupportedSchema);
        }
        if self.categories.is_empty() {
            return Err(NiagaraSecurityDocumentError::EmptyCategorySet);
        }
        let categories = CategoryCatalog::new(self.categories.clone())
            .map_err(NiagaraSecurityDocumentError::Category)?;
        let policy = NiagaraPermissionPolicy::new(categories.clone(), self.role_grants.clone())
            .map_err(NiagaraSecurityDocumentError::Policy)?;
        let objects = ObjectSlotSecurityCatalog::new(&categories, self.objects.clone())
            .map_err(NiagaraSecurityDocumentError::ObjectCatalog)?;
        Ok(ValidatedNiagaraSecurity { categories, policy, objects })
    }

    /// Canonical bounded JSON representation for a transaction-manifest
    /// resource. The caller must commit it in the same manifest generation as
    /// the Project/Station resources; storing it separately is not equivalent.
    pub fn encode(&self) -> Result<Vec<u8>, NiagaraSecurityDocumentError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)
            .map_err(|_| NiagaraSecurityDocumentError::InvalidEncoding)?;
        if bytes.len() > MAX_NIAGARA_SECURITY_DOCUMENT_BYTES {
            return Err(NiagaraSecurityDocumentError::TooLarge);
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, NiagaraSecurityDocumentError> {
        if bytes.len() > MAX_NIAGARA_SECURITY_DOCUMENT_BYTES {
            return Err(NiagaraSecurityDocumentError::TooLarge);
        }
        let document: Self = serde_json::from_slice(bytes)
            .map_err(|_| NiagaraSecurityDocumentError::InvalidEncoding)?;
        document.validate()?;
        Ok(document)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::niagara_permissions::{
        NiagaraPermissionAction, NiagaraPermissionLevel,
    };
    use std::collections::BTreeMap;

    fn fixture() -> NiagaraSecurityDocument {
        NiagaraSecurityDocument {
            schema_version: NIAGARA_SECURITY_SCHEMA_VERSION,
            categories: vec![
                CategoryDefinition { id: "components".into(), parent_id: None },
                CategoryDefinition { id: "points".into(), parent_id: Some("components".into()) },
            ],
            role_grants: vec![NiagaraRoleGrant {
                role_id: "operator".into(),
                category_id: "components".into(),
                level: NiagaraPermissionLevel::Operator,
                action: NiagaraPermissionAction::Read,
            }],
            objects: vec![ObjectSecurityDescriptor {
                object_id: "project/site-a/station/s1/point/p1".into(),
                category_ids: vec!["points".into()],
                slot_levels: BTreeMap::from([
                    ("value".into(), NiagaraPermissionLevel::Operator),
                    ("facets".into(), NiagaraPermissionLevel::Admin),
                ]),
            }],
        }
    }

    #[test]
    fn canonical_document_round_trips_and_revalidates() {
        let document = fixture();
        let encoded = document.encode().unwrap();
        let decoded = NiagaraSecurityDocument::decode(&encoded).unwrap();
        assert_eq!(decoded, document);
        let validated = decoded.validate().unwrap();
        assert!(validated.objects.contains_object("project/site-a/station/s1/point/p1"));
    }

    #[test]
    fn unsupported_schema_and_unknown_categories_fail_closed() {
        let mut document = fixture();
        document.schema_version += 1;
        assert_eq!(document.validate(), Err(NiagaraSecurityDocumentError::UnsupportedSchema));

        let mut document = fixture();
        document.objects[0].category_ids = vec!["missing".into()];
        assert!(matches!(
            document.validate(),
            Err(NiagaraSecurityDocumentError::ObjectCatalog(
                ObjectCatalogBuildError::UnknownCategory
            ))
        ));
    }

    #[test]
    fn malformed_or_oversized_documents_are_rejected() {
        assert_eq!(
            NiagaraSecurityDocument::decode(b"{"),
            Err(NiagaraSecurityDocumentError::InvalidEncoding)
        );
        assert_eq!(
            NiagaraSecurityDocument::decode(&vec![b' '; MAX_NIAGARA_SECURITY_DOCUMENT_BYTES + 1]),
            Err(NiagaraSecurityDocumentError::TooLarge)
        );
    }
}
