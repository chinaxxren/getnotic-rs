//! The 思维导图 tab: the server's Markdown outline drawn as gpui-flow's own
//! mind map example draws it (`examples/mindmap.rs`): a root card, branch
//! cards and leaf chips sized to their text, joined left to right by edges in
//! one color per first-level branch. Clicking a node with children folds or
//! unfolds it, like the web page's markmap view.
//!
//! The ported graph scales node positions with zoom but not node content, so
//! the renderer reads the zoom and scales text, padding and radius itself;
//! boxes then shrink with the gaps between them and edges stay attached.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use getnotic_ai::getnotic_summary::MindmapNode;
use gpui_kit::{
    App, AppContext as _, Entity, FontWeight, IntoElement, ParentElement as _, Styled as _, div,
    px, rgb,
};

use crate::i18n::h_flex;
use crate::theme::LbThemeExt as _;
use crate::ui::flow::{
    EdgeType, FlowEdge, FlowGraph, FlowNode, FlowState, HandleDef, HandlePosition,
};

/// Horizontal space between a column's widest node and the next column.
const COLUMN_GAP: f32 = 120.;
/// Vertical space between sibling nodes.
const GAP: f32 = 14.;
/// Labels wrap past this width.
const MAX_WIDTH: f32 = 320.;
/// Room for the folded badge ("+3") beside a label.
const BADGE_WIDTH: f32 = 34.;
/// The example's branch colors (orange, blue, green), then two more.
const BRANCH: [u32; 5] = [0xE8A87C, 0x7EB8DA, 0x82C991, 0xC39BD3, 0xF0C674];

#[derive(Clone, Copy)]
struct Palette {
    card: u32,
    card_border: u32,
    leaf: u32,
    text: u32,
    text_dim: u32,
}

/// Use dark cards with light text in dark mode, and light cards with dark text
/// in light mode. The old branch was inverted, making dark mode unreadable.
fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            card: 0x24272D,
            card_border: 0x454A54,
            leaf: 0x1D2025,
            text: 0xFFFFFF,
            text_dim: 0xD9DDE5,
        }
    } else {
        Palette {
            card: 0xFFFFFF,
            card_border: 0xD9D9DE,
            leaf: 0xF7F8FA,
            text: 0x1D1D1F,
            text_dim: 0x575757,
        }
    }
}

/// Node kinds, as the example names its renderers.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Root,
    Branch,
    Leaf,
}

impl Kind {
    fn of(depth: usize, has_children: bool) -> Self {
        match (depth, has_children) {
            (0, _) => Kind::Root,
            (_, true) => Kind::Branch,
            _ => Kind::Leaf,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Root => "root",
            Kind::Branch => "branch",
            Kind::Leaf => "leaf",
        }
    }

    fn parse(name: &str) -> Self {
        match name {
            "root" => Kind::Root,
            "branch" => Kind::Branch,
            _ => Kind::Leaf,
        }
    }

    /// (font size, horizontal padding, vertical padding, line height), unzoomed.
    fn metrics(self) -> (f32, f32, f32, f32) {
        match self {
            Kind::Root => (18., 24., 14., 26.),
            Kind::Branch => (15., 16., 9., 21.),
            Kind::Leaf => (12., 12., 5., 17.),
        }
    }
}

/// Node ids are the path from the root ("n", "n.0", "n.0.2"), so they stay
/// the same when another branch folds and the folded set can name them.
type Folded = Rc<RefCell<HashSet<String>>>;

/// The graph for `root`, fitted to the tab; scroll or pinch to zoom, click a
/// node to fold or unfold its children.
pub(crate) fn build(root: &MindmapNode, cx: &mut App) -> Entity<FlowGraph> {
    let folded: Folded = Rc::default();
    let (nodes, edges) = layout(root, &folded.borrow());
    let state = cx.new(|_| {
        let mut state = FlowState::new(nodes, edges);
        state.min_zoom = 0.25;
        state.max_zoom = 2.0;
        state.node_dimensions_scale_with_zoom = true;
        state
    });
    let zoom_state = state.clone();
    let tree = root.clone();
    cx.new(move |cx| {
        FlowGraph::new(state, cx)
            .no_node_chrome()
            .no_handles()
            .fit_view_on_mount(40.)
            .transparent_background()
            .no_background_pattern()
            .show_zoom_controls()
            .default_renderer(move |node, _, cx| {
                let zoom = zoom_state.read(cx).viewport.zoom;
                render_node(node, zoom, &palette(cx.lb().dark))
            })
            .on_node_click(move |id, state| {
                let id = id.to_string();
                {
                    let mut folded = folded.borrow_mut();
                    if !folded.remove(&id) {
                        // Only nodes with children fold.
                        if !has_children(&tree, &id) {
                            return;
                        }
                        folded.insert(id);
                    }
                }
                // Re-layout; fit_view_on_mount refits after this set of nodes is measured.
                let (nodes, edges) = layout(&tree, &folded.borrow());
                state.set_nodes(nodes);
                state.set_edges(edges);
            })
    })
}

/// Whether the node at path `id` has children.
fn has_children(root: &MindmapNode, id: &str) -> bool {
    let mut node = root;
    for part in id.split('.').skip(1) {
        match part
            .parse::<usize>()
            .ok()
            .and_then(|ix| node.children.get(ix))
        {
            Some(child) => node = child,
            None => return false,
        }
    }
    !node.children.is_empty()
}

/// Nodes and edges of the tree with `folded` subtrees hidden.
fn layout(root: &MindmapNode, folded: &HashSet<String>) -> (Vec<FlowNode>, Vec<FlowEdge>) {
    let mut widths = Vec::new();
    column_widths(root, 0, "n", folded, &mut widths);
    let columns: Vec<f32> = widths
        .iter()
        .scan(0f32, |x, w| {
            let at = *x;
            *x += w + COLUMN_GAP;
            Some(at)
        })
        .collect();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut next_y = 0f32;
    let mut out = Out {
        columns: &columns,
        folded,
        next_y: &mut next_y,
        nodes: &mut nodes,
        edges: &mut edges,
    };
    place(root, 0, "n", None, None, &mut out);
    (nodes, edges)
}

/// One node in the example's style, scaled to `zoom`. A folded node shows how
/// many children it hides.
fn render_node(node: &FlowNode, zoom: f32, colors: &Palette) -> gpui_kit::AnyElement {
    let name = node.node_type.as_deref().unwrap_or("leaf");
    let (kind_name, hidden) = match name.split_once('+') {
        Some((kind, count)) => (kind, count.parse::<usize>().ok()),
        None => (name, None),
    };
    let kind = Kind::parse(kind_name);
    let (size, pad_x, pad_y, line) = kind.metrics();
    let (bg, text, weight, radius) = match kind {
        Kind::Root => (colors.card, colors.text, FontWeight::BOLD, 12.),
        Kind::Branch => (colors.card, colors.text, FontWeight::MEDIUM, 8.),
        Kind::Leaf => (colors.leaf, colors.text_dim, FontWeight::NORMAL, 6.),
    };
    h_flex()
        .max_w(px((MAX_WIDTH
            + if hidden.is_some() { BADGE_WIDTH } else { 0. })
            * zoom))
        .gap(px(6. * zoom))
        .items_center()
        .px(px(pad_x * zoom))
        .py(px(pad_y * zoom))
        .rounded(px(radius * zoom))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(colors.card_border))
        .text_size(px(size * zoom))
        .line_height(px(line * zoom))
        .font_weight(weight)
        .text_color(rgb(text))
        .cursor_pointer()
        .child(div().min_w_0().child(node.label.clone()))
        .children(hidden.map(|count| {
            div()
                .flex_none()
                .px(px(6. * zoom))
                .rounded_full()
                .bg(rgb(colors.card_border))
                .text_size(px(11. * zoom))
                .line_height(px(16. * zoom))
                .text_color(rgb(colors.text_dim))
                .child(format!("+{count}"))
        }))
        .into_any_element()
}

/// Estimated (width, height) of a label, unzoomed. CJK glyphs are about one
/// em wide, Latin letters about half.
fn node_size(text: &str, kind: Kind, badge: bool) -> (f32, f32) {
    let (size, pad_x, pad_y, line) = kind.metrics();
    let ems: f32 = text
        .chars()
        .map(|c| if (c as u32) >= 0x2E80 { 1.0 } else { 0.55 })
        .sum();
    let text_width = ems * size;
    let inner = MAX_WIDTH - pad_x * 2.;
    let lines = (text_width / inner).ceil().max(1.);
    let extra = if badge { BADGE_WIDTH } else { 0. };
    let width = (text_width.min(inner) + pad_x * 2. + 2. + extra).max(48.);
    (width, lines * line + pad_y * 2. + 2.)
}

/// The widest visible node at each depth, so each column clears the previous one.
fn column_widths(
    node: &MindmapNode,
    depth: usize,
    id: &str,
    folded: &HashSet<String>,
    widths: &mut Vec<f32>,
) {
    let skip = node.text.trim().is_empty() && depth == 0 && id == "n";
    if !skip {
        if widths.len() <= depth {
            widths.resize(depth + 1, 0.);
        }
        let closed = folded.contains(id) && !node.children.is_empty();
        let kind = Kind::of(depth, !node.children.is_empty());
        widths[depth] = widths[depth].max(node_size(node.text.trim(), kind, closed).0);
        if closed {
            return;
        }
    }
    for (ix, child) in node.children.iter().enumerate() {
        let child_id = format!("{id}.{ix}");
        column_widths(
            child,
            if skip { 0 } else { depth + 1 },
            &child_id,
            folded,
            widths,
        );
    }
}

/// What `place` writes to while it walks the tree.
struct Out<'a> {
    columns: &'a [f32],
    folded: &'a HashSet<String>,
    next_y: &'a mut f32,
    nodes: &'a mut Vec<FlowNode>,
    edges: &'a mut Vec<FlowEdge>,
}

/// Places `node` and its visible subtree; returns its vertical center. Leaves
/// (and folded nodes) stack top to bottom by their own heights and a parent
/// centers on its children.
fn place(
    node: &MindmapNode,
    depth: usize,
    id: &str,
    parent: Option<&str>,
    branch: Option<usize>,
    out: &mut Out,
) -> f32 {
    // An untitled root (an outline without `#`) is skipped: its children
    // become the top-level nodes.
    if node.text.trim().is_empty() && parent.is_none() && id == "n" {
        let mut first = None;
        for (ix, child) in node.children.iter().enumerate() {
            let center = place(child, 0, &format!("{id}.{ix}"), None, Some(ix), out);
            first.get_or_insert(center);
        }
        return first.unwrap_or(0.);
    }
    let closed = out.folded.contains(id) && !node.children.is_empty();
    let kind = Kind::of(depth, !node.children.is_empty());
    let (_, height) = node_size(node.text.trim(), kind, closed);
    let index = out.nodes.len();
    out.nodes.push(FlowNode::new(id.to_string(), 0., 0.));
    let center = if node.children.is_empty() || closed {
        let center = *out.next_y + height / 2.;
        *out.next_y += height + GAP;
        center
    } else {
        let centers: Vec<f32> = node
            .children
            .iter()
            .enumerate()
            .map(|(ix, child)| {
                // First-level children start the branches and their colors.
                let child_branch = if depth == 0 { Some(ix) } else { branch };
                place(
                    child,
                    depth + 1,
                    &format!("{id}.{ix}"),
                    Some(id),
                    child_branch,
                    out,
                )
            })
            .collect();
        // Keep a tall parent from overlapping the next sibling group.
        let middle = (centers[0] + centers[centers.len() - 1]) / 2.;
        *out.next_y = out.next_y.max(middle + height / 2. + GAP);
        middle
    };
    let mut handles = Vec::new();
    if parent.is_some() {
        handles.push(HandleDef::target(HandlePosition::Left));
    }
    if !node.children.is_empty() && !closed {
        handles.push(HandleDef::source(HandlePosition::Right));
    }
    let node_type = if closed {
        format!("{}+{}", kind.name(), descendants(node))
    } else {
        kind.name().to_string()
    };
    let x = out.columns.get(depth).copied().unwrap_or(0.);
    out.nodes[index] = FlowNode::new(id.to_string(), x, center - height / 2.)
        .label(node.text.trim().to_string())
        .node_type(node_type)
        .handles(handles);
    out.nodes[index].draggable = false;
    if let Some(parent) = parent {
        let mut edge = FlowEdge::new(format!("e{id}"), parent.to_string(), id.to_string());
        edge.edge_type = EdgeType::default();
        edge.color = Some(BRANCH[branch.unwrap_or(0) % BRANCH.len()]);
        edge.stroke_width = Some(if depth == 1 { 3.0 } else { 2.0 });
        edge.selectable = false;
        edge.deletable = false;
        out.edges.push(edge);
    }
    center
}

/// How many nodes a folded node hides.
fn descendants(node: &MindmapNode) -> usize {
    node.children.iter().map(|c| 1 + descendants(c)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> MindmapNode {
        let leaf = |t: &str| MindmapNode {
            text: t.into(),
            children: vec![],
        };
        MindmapNode {
            text: "root".into(),
            children: vec![
                MindmapNode {
                    text: "a".into(),
                    children: vec![leaf("a1"), leaf("a2")],
                },
                leaf("b"),
            ],
        }
    }

    #[test]
    fn folding_a_branch_hides_its_children_and_unfolding_restores_them() {
        let root = tree();
        let (nodes, edges) = layout(&root, &HashSet::new());
        assert_eq!(nodes.len(), 5);
        assert_eq!(edges.len(), 4);
        assert!(has_children(&root, "n.0"));
        assert!(!has_children(&root, "n.1"));

        let folded: HashSet<String> = ["n.0".to_string()].into();
        let (nodes, edges) = layout(&root, &folded);
        assert_eq!(nodes.len(), 3);
        assert_eq!(edges.len(), 2);
        let a = nodes.iter().find(|n| n.id.as_ref() == "n.0").unwrap();
        assert_eq!(a.node_type.as_deref(), Some("branch+2"));
        assert!(a.handles.iter().all(|h| h.position == HandlePosition::Left));
    }

    #[test]
    fn layout_estimates_do_not_mark_nodes_as_measured() {
        let (nodes, _) = layout(&tree(), &HashSet::new());
        assert!(
            nodes
                .iter()
                .all(|node| { node.measured_width.is_none() && node.measured_height.is_none() })
        );
    }

    fn brightness(color: u32) -> u32 {
        ((color >> 16) & 0xff) + ((color >> 8) & 0xff) + (color & 0xff)
    }

    #[test]
    fn mindmap_card_text_contrasts_with_both_themes() {
        let dark = palette(true);
        let light = palette(false);

        assert!(brightness(dark.text) > brightness(dark.card));
        assert!(brightness(dark.text_dim) > brightness(dark.leaf));
        assert!(brightness(light.text) < brightness(light.card));
        assert!(brightness(light.text_dim) < brightness(light.leaf));
    }
}
