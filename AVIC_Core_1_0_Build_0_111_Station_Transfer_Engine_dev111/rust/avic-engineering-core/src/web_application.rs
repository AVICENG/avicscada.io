//! Typed Web Application / Published Page contract owned by Rust Engineering Core.
//!
//! This module intentionally contains no HTML/JavaScript execution, HTTP routing,
//! filesystem persistence, authentication, or field writes. It validates typed
//! page documents and creates immutable publication payloads. A host must still
//! provide transactional persistence, server-side RBAC, and the Published Runtime.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const WEB_APPLICATION_SCHEMA_VERSION: u16 = 1;
pub const MAX_PAGE_ID_BYTES: usize = 128;
pub const MAX_PAGE_TITLE_BYTES: usize = 256;
pub const MAX_PAGE_SLUG_BYTES: usize = 96;
pub const MAX_PAGE_ELEMENTS: usize = 10_000;
pub const MAX_GRAPHIC_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PAGE_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
}

fn valid_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PAGE_SLUG_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebApplicationDocument {
    pub schema_version: u16,
    pub station_id: String,
    pub revision: u64,
    pub nodes: Vec<WebPageNode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebPageNodeKind {
    Site,
    Folder,
    Page,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPageNode {
    pub id: String,
    pub station_id: String,
    pub parent_id: Option<String>,
    pub kind: WebPageNodeKind,
    pub name: String,
    /// URL segment for Folder/Page; Site is the root and has no slug.
    pub slug: Option<String>,
    pub revision: u64,
    pub page: Option<PageDocument>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageDocument {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub elements: Vec<PageElement>,
    /// Stable Graphics document IDs. Snapshot bytes are supplied by the
    /// trusted Graphics service when a publication is built.
    pub graphic_document_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageElementKind {
    Heading,
    Text,
    Card,
    Image,
    PointValue,
    Graphic,
    Divider,
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageElement {
    pub id: String,
    pub kind: PageElementKind,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub text: Option<String>,
    pub point_id: Option<String>,
    pub graphic_document_id: Option<String>,
    pub asset_id: Option<String>,
    pub href: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageValidationContext {
    pub station_id: String,
    pub point_ids: BTreeSet<String>,
    pub graphic_document_ids: BTreeSet<String>,
    pub asset_ids: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebApplicationError {
    InvalidSchemaVersion,
    InvalidStationId,
    TooManyNodes,
    InvalidNodeId(String),
    DuplicateNodeId(String),
    WrongNodeStation(String),
    InvalidNodeName(String),
    InvalidParent(String),
    InvalidNodeKind(String),
    InvalidSlug(String),
    DuplicateSiblingSlug(String),
    UnexpectedPagePayload(String),
    MissingPagePayload(String),
    InvalidPageTitle(String),
    InvalidPageSize(String),
    TooManyElements(String),
    InvalidElementId(String),
    DuplicateElementId(String),
    InvalidElementGeometry(String),
    MissingPointBinding(String),
    UnknownPoint(String),
    MissingGraphicReference(String),
    UnknownGraphic(String),
    MissingAsset(String),
    UnknownAsset(String),
    UnsafeUrl(String),
    InvalidSnapshot(String),
    SnapshotTooLarge,
    Serialization(String),
}

impl WebApplicationDocument {
    /// Validate the complete station-scoped tree and all page references.
    /// The caller must load the context from the same committed engineering
    /// generation as this document and persist with atomic revision CAS.
    pub fn validate(&self, context: &PageValidationContext) -> Result<(), WebApplicationError> {
        if self.schema_version != WEB_APPLICATION_SCHEMA_VERSION {
            return Err(WebApplicationError::InvalidSchemaVersion);
        }
        if !valid_id(&self.station_id) || self.station_id != context.station_id {
            return Err(WebApplicationError::InvalidStationId);
        }
        if self.nodes.len() > 100_000 {
            return Err(WebApplicationError::TooManyNodes);
        }

        let mut ids = BTreeSet::new();
        for node in &self.nodes {
            if !valid_id(&node.id) {
                return Err(WebApplicationError::InvalidNodeId(node.id.clone()));
            }
            if !ids.insert(node.id.as_str()) {
                return Err(WebApplicationError::DuplicateNodeId(node.id.clone()));
            }
            if node.station_id != self.station_id {
                return Err(WebApplicationError::WrongNodeStation(node.id.clone()));
            }
            if node.name.trim().is_empty() || node.name.len() > MAX_PAGE_TITLE_BYTES {
                return Err(WebApplicationError::InvalidNodeName(node.id.clone()));
            }
            match node.kind {
                WebPageNodeKind::Site => {
                    if node.parent_id.is_some() || node.slug.is_some() || node.page.is_some() {
                        return Err(WebApplicationError::InvalidNodeKind(node.id.clone()));
                    }
                }
                WebPageNodeKind::Folder => {
                    if node.parent_id.is_none() || node.page.is_some() {
                        return Err(WebApplicationError::InvalidNodeKind(node.id.clone()));
                    }
                    let slug = node.slug.as_deref().unwrap_or_default();
                    if !valid_slug(slug) {
                        return Err(WebApplicationError::InvalidSlug(node.id.clone()));
                    }
                }
                WebPageNodeKind::Page => {
                    if node.parent_id.is_none() {
                        return Err(WebApplicationError::InvalidNodeKind(node.id.clone()));
                    }
                    let slug = node.slug.as_deref().unwrap_or_default();
                    if !valid_slug(slug) {
                        return Err(WebApplicationError::InvalidSlug(node.id.clone()));
                    }
                    let page = node
                        .page
                        .as_ref()
                        .ok_or_else(|| WebApplicationError::MissingPagePayload(node.id.clone()))?;
                    validate_page(node, page, context)?;
                }
            }
        }

        let root_sites = self
            .nodes
            .iter()
            .filter(|node| node.kind == WebPageNodeKind::Site)
            .count();
        if root_sites != 1 {
            return Err(WebApplicationError::InvalidNodeKind(
                "exactly one root Site is required".to_owned(),
            ));
        }
        let by_id: std::collections::BTreeMap<_, _> = self
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        let mut sibling_slugs = BTreeSet::new();
        for node in &self.nodes {
            if let Some(parent_id) = &node.parent_id {
                let parent = by_id
                    .get(parent_id.as_str())
                    .ok_or_else(|| WebApplicationError::InvalidParent(node.id.clone()))?;
                if parent.station_id != node.station_id
                    || !matches!(parent.kind, WebPageNodeKind::Site | WebPageNodeKind::Folder)
                {
                    return Err(WebApplicationError::InvalidParent(node.id.clone()));
                }
                let slug = node.slug.as_deref().unwrap_or_default();
                if !sibling_slugs.insert((parent_id.as_str(), slug)) {
                    return Err(WebApplicationError::DuplicateSiblingSlug(node.id.clone()));
                }
            }
        }
        Ok(())
    }
}

fn validate_page(
    node: &WebPageNode,
    page: &PageDocument,
    context: &PageValidationContext,
) -> Result<(), WebApplicationError> {
    if page.title.trim().is_empty() || page.title.len() > MAX_PAGE_TITLE_BYTES {
        return Err(WebApplicationError::InvalidPageTitle(node.id.clone()));
    }
    if !(320..=20_000).contains(&page.width) || !(240..=20_000).contains(&page.height) {
        return Err(WebApplicationError::InvalidPageSize(node.id.clone()));
    }
    if page.elements.len() > MAX_PAGE_ELEMENTS {
        return Err(WebApplicationError::TooManyElements(node.id.clone()));
    }
    let graphic_ids: BTreeSet<_> = page
        .graphic_document_ids
        .iter()
        .map(String::as_str)
        .collect();
    if graphic_ids.len() != page.graphic_document_ids.len() {
        return Err(WebApplicationError::MissingGraphicReference(
            node.id.clone(),
        ));
    }
    for graphic_id in &graphic_ids {
        if !context.graphic_document_ids.contains(*graphic_id) {
            return Err(WebApplicationError::UnknownGraphic(
                (*graphic_id).to_owned(),
            ));
        }
    }

    let mut element_ids = BTreeSet::new();
    for element in &page.elements {
        if !valid_id(&element.id) {
            return Err(WebApplicationError::InvalidElementId(element.id.clone()));
        }
        if !element_ids.insert(element.id.as_str()) {
            return Err(WebApplicationError::DuplicateElementId(element.id.clone()));
        }
        if element.width < 1
            || element.height < 1
            || element.x.saturating_add(element.width) > 100_000
            || element.y.saturating_add(element.height) > 100_000
        {
            return Err(WebApplicationError::InvalidElementGeometry(
                element.id.clone(),
            ));
        }
        match element.kind {
            PageElementKind::PointValue => {
                let point_id = element
                    .point_id
                    .as_deref()
                    .ok_or_else(|| WebApplicationError::MissingPointBinding(element.id.clone()))?;
                if !context.point_ids.contains(point_id) {
                    return Err(WebApplicationError::UnknownPoint(point_id.to_owned()));
                }
            }
            PageElementKind::Graphic => {
                let graphic_id = element.graphic_document_id.as_deref().ok_or_else(|| {
                    WebApplicationError::MissingGraphicReference(element.id.clone())
                })?;
                if !graphic_ids.contains(graphic_id) {
                    return Err(WebApplicationError::UnknownGraphic(graphic_id.to_owned()));
                }
            }
            PageElementKind::Image => {
                let asset_id = element
                    .asset_id
                    .as_deref()
                    .ok_or_else(|| WebApplicationError::MissingAsset(element.id.clone()))?;
                if !context.asset_ids.contains(asset_id) {
                    return Err(WebApplicationError::UnknownAsset(asset_id.to_owned()));
                }
            }
            PageElementKind::Link => {
                if let Some(href) = element.href.as_deref() {
                    if !safe_link(href) {
                        return Err(WebApplicationError::UnsafeUrl(element.id.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn safe_link(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.len() <= 2048
        && !value.starts_with("//")
        && !value.chars().any(char::is_control)
        && (value.starts_with('/')
            || value.starts_with('#')
            || value.starts_with("https://")
            || value.starts_with("http://")
            || value.starts_with("mailto:"))
        && !value.to_ascii_lowercase().starts_with("javascript:")
        && !value.to_ascii_lowercase().starts_with("data:")
        && !value.to_ascii_lowercase().starts_with("vbscript:")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenGraphicSnapshot {
    pub document_id: String,
    pub revision: u64,
    pub canonical_payload: Vec<u8>,
    pub sha256: String,
}

impl FrozenGraphicSnapshot {
    pub fn new(
        document_id: impl Into<String>,
        revision: u64,
        canonical_payload: Vec<u8>,
    ) -> Result<Self, WebApplicationError> {
        let document_id = document_id.into();
        if !valid_id(&document_id) || canonical_payload.is_empty() {
            return Err(WebApplicationError::InvalidSnapshot(document_id));
        }
        if canonical_payload.len() > MAX_GRAPHIC_SNAPSHOT_BYTES {
            return Err(WebApplicationError::SnapshotTooLarge);
        }
        let sha256 = sha256_hex(&canonical_payload);
        Ok(Self {
            document_id,
            revision,
            canonical_payload,
            sha256,
        })
    }

    pub fn verify(&self) -> bool {
        valid_id(&self.document_id)
            && !self.canonical_payload.is_empty()
            && self.canonical_payload.len() <= MAX_GRAPHIC_SNAPSHOT_BYTES
            && self.sha256 == sha256_hex(&self.canonical_payload)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedPageSnapshot {
    pub schema_version: u16,
    pub station_id: String,
    pub page_id: String,
    pub publication_revision: u64,
    pub source_page_revision: u64,
    pub page: PageDocument,
    pub graphics: Vec<FrozenGraphicSnapshot>,
    pub sha256: String,
}

impl PublishedPageSnapshot {
    /// Build an immutable, content-addressed page snapshot. The caller must
    /// supply frozen Graphics payloads read from the same committed generation.
    pub fn build(
        station_id: impl Into<String>,
        page_id: impl Into<String>,
        publication_revision: u64,
        source_page_revision: u64,
        page: PageDocument,
        graphics: Vec<FrozenGraphicSnapshot>,
    ) -> Result<Self, WebApplicationError> {
        let station_id = station_id.into();
        let page_id = page_id.into();
        if !valid_id(&station_id) || !valid_id(&page_id) {
            return Err(WebApplicationError::InvalidSnapshot(page_id));
        }
        if graphics.iter().any(|snapshot| !snapshot.verify()) {
            return Err(WebApplicationError::InvalidSnapshot(
                "graphic snapshot digest mismatch".to_owned(),
            ));
        }
        let expected_graphics: BTreeSet<_> = page
            .graphic_document_ids
            .iter()
            .map(String::as_str)
            .collect();
        let actual_graphics: BTreeSet<_> = graphics
            .iter()
            .map(|snapshot| snapshot.document_id.as_str())
            .collect();
        if expected_graphics.len() != page.graphic_document_ids.len()
            || actual_graphics.len() != graphics.len()
            || expected_graphics != actual_graphics
        {
            return Err(WebApplicationError::InvalidSnapshot(
                "frozen Graphics snapshots do not exactly match page references".to_owned(),
            ));
        }
        let mut snapshot = Self {
            schema_version: WEB_APPLICATION_SCHEMA_VERSION,
            station_id,
            page_id,
            publication_revision,
            source_page_revision,
            page,
            graphics,
            sha256: String::new(),
        };
        snapshot.sha256 = snapshot.compute_digest()?;
        Ok(snapshot)
    }

    pub fn verify(&self) -> Result<bool, WebApplicationError> {
        if self.schema_version != WEB_APPLICATION_SCHEMA_VERSION
            || !self.graphics.iter().all(FrozenGraphicSnapshot::verify)
        {
            return Ok(false);
        }
        Ok(self.sha256 == self.compute_digest()?)
    }

    fn compute_digest(&self) -> Result<String, WebApplicationError> {
        let mut unsigned = self.clone();
        unsigned.sha256.clear();
        let bytes = serde_json::to_vec(&unsigned)
            .map_err(|error| WebApplicationError::Serialization(error.to_string()))?;
        Ok(sha256_hex(&bytes))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> PageValidationContext {
        PageValidationContext {
            station_id: "station-1".to_owned(),
            point_ids: ["point-1".to_owned()].into_iter().collect(),
            graphic_document_ids: ["graphic-1".to_owned()].into_iter().collect(),
            asset_ids: ["asset-1".to_owned()].into_iter().collect(),
        }
    }

    fn valid_document() -> WebApplicationDocument {
        WebApplicationDocument {
            schema_version: WEB_APPLICATION_SCHEMA_VERSION,
            station_id: "station-1".to_owned(),
            revision: 1,
            nodes: vec![
                WebPageNode {
                    id: "site-1".to_owned(),
                    station_id: "station-1".to_owned(),
                    parent_id: None,
                    kind: WebPageNodeKind::Site,
                    name: "Operator".to_owned(),
                    slug: None,
                    revision: 1,
                    page: None,
                },
                WebPageNode {
                    id: "page-1".to_owned(),
                    station_id: "station-1".to_owned(),
                    parent_id: Some("site-1".to_owned()),
                    kind: WebPageNodeKind::Page,
                    name: "AHU".to_owned(),
                    slug: Some("ahu".to_owned()),
                    revision: 1,
                    page: Some(PageDocument {
                        title: "AHU".to_owned(),
                        width: 1280,
                        height: 720,
                        elements: vec![PageElement {
                            id: "value-1".to_owned(),
                            kind: PageElementKind::PointValue,
                            x: 10,
                            y: 10,
                            width: 120,
                            height: 40,
                            text: None,
                            point_id: Some("point-1".to_owned()),
                            graphic_document_id: None,
                            asset_id: None,
                            href: None,
                        }],
                        graphic_document_ids: vec![],
                    }),
                },
            ],
        }
    }

    #[test]
    fn accepts_station_scoped_page_with_canonical_point_reference() {
        assert_eq!(valid_document().validate(&context()), Ok(()));
    }

    #[test]
    fn rejects_point_reference_outside_station_catalog() {
        let mut document = valid_document();
        document.nodes[1].page.as_mut().unwrap().elements[0].point_id =
            Some("point-from-another-station".to_owned());
        assert_eq!(
            document.validate(&context()),
            Err(WebApplicationError::UnknownPoint(
                "point-from-another-station".to_owned()
            ))
        );
    }

    #[test]
    fn rejects_unsafe_operator_link() {
        let mut document = valid_document();
        let page = document.nodes[1].page.as_mut().unwrap();
        page.elements[0].kind = PageElementKind::Link;
        page.elements[0].point_id = None;
        page.elements[0].href = Some("javascript:alert(1)".to_owned());
        assert_eq!(
            document.validate(&context()),
            Err(WebApplicationError::UnsafeUrl("value-1".to_owned()))
        );
    }

    #[test]
    fn publication_rejects_missing_frozen_graphics_snapshot() {
        let page = PageDocument {
            title: "AHU".to_owned(),
            width: 1280,
            height: 720,
            elements: vec![],
            graphic_document_ids: vec!["graphic-1".to_owned()],
        };
        assert_eq!(
            PublishedPageSnapshot::build("station-1", "page-1", 2, 1, page, vec![],),
            Err(WebApplicationError::InvalidSnapshot(
                "frozen Graphics snapshots do not exactly match page references".to_owned()
            ))
        );
    }

    #[test]
    fn published_snapshot_is_content_addressed_and_detects_tampering() {
        let graphic =
            FrozenGraphicSnapshot::new("graphic-1", 4, br#"{"document":"frozen"}"#.to_vec())
                .unwrap();
        let mut page = valid_document().nodes[1].page.clone().unwrap();
        page.graphic_document_ids.push("graphic-1".into());
        page.elements.push(PageElement {
            id: "graphic-reference-1".into(),
            kind: PageElementKind::Graphic,
            x: 200,
            y: 10,
            width: 240,
            height: 180,
            text: None,
            point_id: None,
            graphic_document_id: Some("graphic-1".into()),
            asset_id: None,
            href: None,
        });
        let mut published =
            PublishedPageSnapshot::build("station-1", "page-1", 2, 1, page, vec![graphic]).unwrap();
        assert_eq!(published.verify(), Ok(true));
        published.page.title = "Tampered".to_owned();
        assert_eq!(published.verify(), Ok(false));
    }
}
