//! Canonical engineering model shared by Workbench, compiler and deployment.
//! Persistence and HTTP transport are intentionally outside this crate.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(String);

impl ObjectId {
    pub fn new(value: impl Into<String>) -> Result<Self, ModelError> {
        let value = value.into();
        if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
            return Err(ModelError::InvalidId);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Project,
    Station,
    Network,
    Driver,
    Controller,
    Point,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineeringObject {
    pub id: ObjectId,
    pub parent_id: Option<ObjectId>,
    pub kind: ObjectKind,
    pub name: String,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelError {
    InvalidId,
    InvalidName,
    DuplicateId,
    MissingParent,
    InvalidParentKind,
    RootMustBeProject,
}

#[derive(Clone, Debug, Default)]
pub struct EngineeringModel {
    objects: BTreeMap<ObjectId, EngineeringObject>,
}

impl EngineeringModel {
    pub fn insert(&mut self, object: EngineeringObject) -> Result<(), ModelError> {
        if object.name.trim().is_empty() || object.name.len() > 256 {
            return Err(ModelError::InvalidName);
        }
        if self.objects.contains_key(&object.id) {
            return Err(ModelError::DuplicateId);
        }
        match (&object.parent_id, object.kind) {
            (None, ObjectKind::Project) => {}
            (None, _) => return Err(ModelError::RootMustBeProject),
            (Some(parent_id), _) => {
                let parent = self
                    .objects
                    .get(parent_id)
                    .ok_or(ModelError::MissingParent)?;
                if !valid_parent(parent.kind, object.kind) {
                    return Err(ModelError::InvalidParentKind);
                }
            }
        }
        self.objects.insert(object.id.clone(), object);
        Ok(())
    }

    pub fn get(&self, id: &ObjectId) -> Option<&EngineeringObject> {
        self.objects.get(id)
    }

    pub fn children_of(&self, parent_id: &ObjectId) -> Vec<&EngineeringObject> {
        self.objects
            .values()
            .filter(|item| item.parent_id.as_ref() == Some(parent_id))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.objects.len()
    }
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

fn valid_parent(parent: ObjectKind, child: ObjectKind) -> bool {
    matches!(
        (parent, child),
        (ObjectKind::Project, ObjectKind::Station)
            | (ObjectKind::Station, ObjectKind::Network)
            | (ObjectKind::Network, ObjectKind::Driver)
            | (ObjectKind::Driver, ObjectKind::Controller)
            | (ObjectKind::Controller, ObjectKind::Point)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(id: &str, parent: Option<&str>, kind: ObjectKind) -> EngineeringObject {
        EngineeringObject {
            id: ObjectId::new(id).unwrap(),
            parent_id: parent.map(|value| ObjectId::new(value).unwrap()),
            kind,
            name: id.to_owned(),
            revision: 1,
        }
    }

    #[test]
    fn accepts_canonical_project_to_point_tree() {
        let mut model = EngineeringModel::default();
        for item in [
            object("p", None, ObjectKind::Project),
            object("s", Some("p"), ObjectKind::Station),
            object("n", Some("s"), ObjectKind::Network),
            object("d", Some("n"), ObjectKind::Driver),
            object("c", Some("d"), ObjectKind::Controller),
            object("pt", Some("c"), ObjectKind::Point),
        ] {
            model.insert(item).unwrap();
        }
        assert_eq!(model.len(), 6);
        assert_eq!(model.children_of(&ObjectId::new("c").unwrap()).len(), 1);
    }

    #[test]
    fn rejects_invalid_parent_relationship() {
        let mut model = EngineeringModel::default();
        model
            .insert(object("p", None, ObjectKind::Project))
            .unwrap();
        assert_eq!(
            model.insert(object("n", Some("p"), ObjectKind::Network)),
            Err(ModelError::InvalidParentKind)
        );
    }
}
