//! Queries: descriptions of topology, evaluated against the context when an operation asks.

use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityType {
    Vertex,
    Edge,
    Face,
    Body,
}

impl EntityType {
    pub fn parse(name: &str) -> Option<EntityType> {
        Some(match name {
            "VERTEX" => EntityType::Vertex,
            "EDGE" => EntityType::Edge,
            "FACE" => EntityType::Face,
            "BODY" => EntityType::Body,
            _ => return None,
        })
    }
}

/// One piece of topology: a body by its slot in the context, or a face, edge or vertex of the
/// body in that slot by its index there. A sketch's region is a face of the sketch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Entity {
    Body(u32),
    Face(u32, u32),
    Edge(u32, u32),
    Vertex(u32, u32),
    /// Region `1` of sketch `0`.
    Region(u32, u32),
    /// Curve `1` of sketch `0`: an edge of the sketch.
    Curve(u32, u32),
}

impl Entity {
    pub fn entity_type(&self) -> EntityType {
        match self {
            Entity::Body(_) => EntityType::Body,
            Entity::Face(..) | Entity::Region(..) => EntityType::Face,
            Entity::Edge(..) | Entity::Curve(..) => EntityType::Edge,
            Entity::Vertex(..) => EntityType::Vertex,
        }
    }

    /// The slot of the body it is, or is part of (None for a sketch's region).
    pub fn body(&self) -> Option<u32> {
        match *self {
            Entity::Body(b) | Entity::Face(b, _) | Entity::Edge(b, _) | Entity::Vertex(b, _) => {
                Some(b)
            }
            Entity::Region(..) | Entity::Curve(..) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    Nothing,
    /// Everything in the context of a type.
    Everything(Option<EntityType>),
    /// What a query evaluated to (`evaluateQuery`'s transient queries).
    Entities(Vec<Entity>),
    /// What the operations whose id starts with this one made.
    CreatedBy(Vec<Rc<str>>, Option<EntityType>),
    OwnedByBody(Rc<Query>, Option<EntityType>),
    Union(Vec<Rc<Query>>),
    Intersection(Vec<Rc<Query>>),
    Subtraction(Rc<Query>, Rc<Query>),
    EntityFilter(Rc<Query>, EntityType),
    /// Bodies of a kind: `SOLID`, `SHEET`, `WIRE`, `POINT`.
    BodyType(Rc<Query>, Rc<str>),
    /// The entities of a type that share a vertex (`false`) or an edge (`true`) with the query's.
    Adjacent(Rc<Query>, bool, EntityType),
    /// A sketch's regions; with `true`, only those with no inner loop.
    SketchRegion(Vec<Rc<str>>, bool),
    /// An extrude's start (`true`) or end caps.
    CapEntity(Vec<Rc<str>>, bool, Option<EntityType>),
    HasAttributeWithValue(Rc<Query>, Rc<str>, Rc<str>),
    /// The query's entity at an index, in the order it evaluates to.
    Nth(Rc<Query>, usize),
}

impl std::fmt::Display for Query {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
