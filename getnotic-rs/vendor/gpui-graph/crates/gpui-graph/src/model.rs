use gpui::{Hsla, SharedString};

/// A vertex in the graph. Build with [`Node::new`] and the builder methods.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Node {
    /// Unique id; edges refer to nodes by this.
    pub id: SharedString,
    /// Text drawn under the node.
    pub label: SharedString,
    /// Vertex type (e.g. `Person`). Nodes of one category share a palette color.
    pub category: SharedString,
    /// Arbitrary key/value pairs, carried along for the host app (details panels, tooltips).
    pub properties: Vec<(SharedString, SharedString)>,
    /// Community / cluster id, typically computed by the database (Louvain,
    /// label propagation, ...). Members are drawn together, outlined by a hull,
    /// and can be collapsed into one node.
    pub group: Option<SharedString>,
    /// Overrides the category / group color.
    pub color: Option<Hsla>,
    /// Overrides [`NodeSizing`](crate::NodeSizing) with a fixed radius, in world units.
    pub size: Option<f32>,
    /// Starting position in world units. The node joins the simulation from
    /// here instead of a generated (phyllotaxis or anchor-ring) position.
    pub position: Option<(f32, f32)>,
    /// Start pinned at [`position`](Self::position) (or at the generated
    /// start position when none is given) instead of integrating forces.
    /// This is the same pin as `NetworkGraph::set_pinned`: a dragged node
    /// stays where it is dropped, and `set_pinned(id, false)`, `unpin_all`
    /// and `relayout` release it.
    pub pinned: bool,
}

impl Node {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        category: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            category: category.into(),
            properties: Vec::new(),
            group: None,
            color: None,
            size: None,
            position: None,
            pinned: false,
        }
    }

    pub fn property(
        mut self,
        key: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        self.properties.push((key.into(), value.into()));
        self
    }

    pub fn group(mut self, group: impl Into<SharedString>) -> Self {
        self.group = Some(group.into());
        self
    }

    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
        self
    }

    pub fn size(mut self, radius: f32) -> Self {
        self.size = Some(radius);
        self
    }

    /// Start the layout at `(x, y)` in world units.
    pub fn position(mut self, x: f32, y: f32) -> Self {
        self.position = Some((x, y));
        self
    }

    /// Start the node pinned at its start position; see [`pinned`](Self::pinned).
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }
}

/// A directed relationship between two nodes. Parallel edges and self-loops are allowed.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Edge {
    pub source: SharedString,
    pub target: SharedString,
    /// Relationship type (e.g. `ACTED_IN`), drawn at the midpoint.
    pub label: SharedString,
    pub properties: Vec<(SharedString, SharedString)>,
    /// Overrides the state stroke width with a fixed width in graph
    /// units; painted scaled by `zoom.sqrt()`.
    pub width: Option<f32>,
    /// Overrides the state stroke colour.
    pub color: Option<Hsla>,
}

impl Edge {
    pub fn new(
        source: impl Into<SharedString>,
        target: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            label: label.into(),
            properties: Vec::new(),
            width: None,
            color: None,
        }
    }

    pub fn property(
        mut self,
        key: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        self.properties.push((key.into(), value.into()));
        self
    }

    /// Override the state stroke width with a fixed width in graph units.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Override the state stroke colour.
    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
        self
    }
}

/// A batch of nodes and edges, as returned by a query.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct GraphData {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl GraphData {
    pub fn new(nodes: Vec<Node>, edges: Vec<Edge>) -> Self {
        Self { nodes, edges }
    }
}
