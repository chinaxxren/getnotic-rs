use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::v_flex;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::theme::LbThemeExt as _;
use crate::ui::flow::edges;
use crate::ui::flow::store::FlowState;
use crate::ui::flow::types::*;

type NodeRendererFn = Box<dyn Fn(&FlowNode, &mut Window, &mut App) -> AnyElement>;

fn visible_nodes_measured(nodes: &[FlowNode]) -> bool {
    nodes
        .iter()
        .filter(|node| !node.hidden)
        .all(|node| node.measured_width.is_some() && node.measured_height.is_some())
}

/// The top-level flow graph component.
///
/// Renders nodes as positioned divs and edges via a canvas paint layer.
pub struct FlowGraph {
    state: Entity<FlowState>,
    focus_handle: FocusHandle,
    node_renderers: HashMap<SharedString, NodeRendererFn>,
    default_renderer: Option<NodeRendererFn>,
    /// Called when a new connection is completed.
    on_connect: Option<Box<dyn Fn(&Connection, &mut FlowState)>>,
    /// Custom validation for connections. Return false to reject.
    is_valid_connection: Option<Box<dyn Fn(&Connection, &FlowState) -> bool>>,
    /// Whether to show the default node wrapper chrome (bg, border, shadow, padding).
    show_node_chrome: bool,
    show_selection_chrome: bool,
    show_handles: bool,
    /// GetNotic: called when a node is clicked (the mind map folds it).
    on_node_click: Option<std::rc::Rc<dyn Fn(&NodeId, &mut FlowState)>>,
    on_node_hover: Option<std::rc::Rc<dyn Fn(&NodeId, bool, &mut FlowState)>>,
    /// Background color for the canvas (default: 0xf8f8f8).
    bg_color: u32,
    /// Dot grid color (default: 0xd4d4d4).
    grid_color: u32,
    /// Background pattern style.
    bg_pattern: BackgroundPattern,
    /// Whether the graph surface should let its parent background show through.
    transparent_background: bool,
    /// Whether to paint the background pattern.
    show_background_pattern: bool,
    show_zoom_controls: bool,
    graph_size: Rc<Cell<(f32, f32)>>,
    /// Node wrapper background color.
    node_bg_color: u32,
    /// Node wrapper border color.
    node_border_color: u32,
    /// Fit once against the actual graph bounds after layout.
    fit_padding: Option<f32>,
    fit_done: Rc<Cell<bool>>,
    last_layout_generation: u64,
}

impl FlowGraph {
    pub fn new(state: Entity<FlowState>, cx: &mut Context<Self>) -> Self {
        let layout_generation = state.read(cx).layout_generation;
        Self {
            state,
            focus_handle: cx.focus_handle(),
            node_renderers: HashMap::new(),
            default_renderer: None,
            on_connect: None,
            is_valid_connection: None,
            show_node_chrome: true,
            show_selection_chrome: true,
            show_handles: true,
            on_node_click: None,
            on_node_hover: None,
            bg_color: 0xf8f8f8,
            grid_color: 0xd4d4d4,
            bg_pattern: BackgroundPattern::Dots,
            transparent_background: false,
            show_background_pattern: true,
            show_zoom_controls: false,
            graph_size: Rc::new(Cell::new((0.0, 0.0))),
            node_bg_color: 0xffffff,
            node_border_color: 0xe2e2e2,
            fit_padding: None,
            fit_done: Rc::new(Cell::new(false)),
            last_layout_generation: layout_generation,
        }
    }

    /// Register a renderer for a specific node type.
    pub fn node_renderer(
        mut self,
        node_type: impl Into<SharedString>,
        renderer: impl Fn(&FlowNode, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.node_renderers
            .insert(node_type.into(), Box::new(renderer));
        self
    }

    /// Set the default renderer for nodes without a specific type renderer.
    pub fn default_renderer(
        mut self,
        renderer: impl Fn(&FlowNode, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.default_renderer = Some(Box::new(renderer));
        self
    }

    /// Set the on_connect callback.
    pub fn on_connect(mut self, callback: impl Fn(&Connection, &mut FlowState) + 'static) -> Self {
        self.on_connect = Some(Box::new(callback));
        self
    }

    /// Hide the default node wrapper chrome (bg, border, shadow, padding).
    pub fn no_node_chrome(mut self) -> Self {
        self.show_node_chrome = false;
        self
    }

    /// Hide the default selected-node border when a custom renderer supplies its own state.
    pub fn no_selection_chrome(mut self) -> Self {
        self.show_selection_chrome = false;
        self
    }

    /// Hide the connection handle dots (GetNotic, for read-only graphs).
    /// GetNotic: runs `callback` with the clicked node and the state.
    pub fn on_node_click(mut self, callback: impl Fn(&NodeId, &mut FlowState) + 'static) -> Self {
        self.on_node_click = Some(std::rc::Rc::new(callback));
        self
    }

    pub fn on_node_hover(
        mut self,
        callback: impl Fn(&NodeId, bool, &mut FlowState) + 'static,
    ) -> Self {
        self.on_node_hover = Some(std::rc::Rc::new(callback));
        self
    }

    pub fn no_handles(mut self) -> Self {
        self.show_handles = false;
        self
    }

    /// Fit the graph once after its container has a real size.
    pub fn fit_view_on_mount(mut self, padding: f32) -> Self {
        self.fit_padding = Some(padding);
        self
    }

    /// Set the canvas background color.
    pub fn bg_color(mut self, color: u32) -> Self {
        self.bg_color = color;
        self
    }

    /// Set the dot grid color.
    pub fn grid_color(mut self, color: u32) -> Self {
        self.grid_color = color;
        self
    }

    /// Set the node wrapper background color.
    pub fn node_bg_color(mut self, color: u32) -> Self {
        self.node_bg_color = color;
        self
    }

    /// Set the node wrapper border color.
    pub fn node_border_color(mut self, color: u32) -> Self {
        self.node_border_color = color;
        self
    }

    /// Set the background pattern (Dots, Lines, Cross).
    pub fn bg_pattern(mut self, pattern: BackgroundPattern) -> Self {
        self.bg_pattern = pattern;
        self
    }

    /// Let the parent surface provide the graph background.
    pub fn transparent_background(mut self) -> Self {
        self.transparent_background = true;
        self
    }

    /// Do not paint a graph background pattern.
    pub fn no_background_pattern(mut self) -> Self {
        self.show_background_pattern = false;
        self
    }

    /// Show zoom in, zoom out, and fit controls in the graph corner.
    pub fn show_zoom_controls(mut self) -> Self {
        self.show_zoom_controls = true;
        self
    }

    /// Set custom connection validation.
    pub fn validate_connection(
        mut self,
        validator: impl Fn(&Connection, &FlowState) -> bool + 'static,
    ) -> Self {
        self.is_valid_connection = Some(Box::new(validator));
        self
    }

    /// Render a single node using the appropriate renderer.
    fn render_node(
        &self,
        node: &FlowNode,
        viewport: &Viewport,
        is_connecting: bool,
        snap_node_id: Option<&NodeId>,
        scale_dimensions_with_zoom: bool,
        entity_id: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if node.hidden {
            return div().into_any_element();
        }

        let (screen_x, screen_y) = viewport.flow_to_screen(node.position);

        // Choose renderer
        let content = if let Some(node_type) = &node.node_type {
            if let Some(renderer) = self.node_renderers.get(node_type) {
                renderer(node, window, cx)
            } else if let Some(renderer) = &self.default_renderer {
                // GetNotic: the default renderer applies to typed nodes too.
                renderer(node, window, cx)
            } else {
                self.render_default_node(node, window, cx)
            }
        } else if let Some(renderer) = &self.default_renderer {
            renderer(node, window, cx)
        } else {
            self.render_default_node(node, window, cx)
        };

        let node_id = node.id.clone();
        let state = self.state.clone();
        let selected = node.selected;
        let dragging = node.dragging;
        let show_chrome = self.show_node_chrome;
        let show_selection_chrome = self.show_selection_chrome;
        let on_node_hover = self.on_node_hover.clone();
        let node_bg = self.node_bg_color;
        let node_border = self.node_border_color;
        let element_id: ElementId = ElementId::Name(node.id.clone());

        // Build handle dot elements (skip if not connecting to reduce overhead)
        // GetNotic: a read-only graph (the mind map) draws no handle dots.
        let handle_elements = if self.show_handles && !node.handles.is_empty() {
            Self::render_handles(
                &node.handles,
                &node.id,
                &state,
                is_connecting,
                snap_node_id,
                node_bg,
                node_border,
            )
        } else {
            Vec::new()
        };

        // Per-node measurement canvas: captures actual wrapper size.
        let measure_state = self.state.clone();
        let measure_node_id = node.id.clone();
        let prev_w = node.measured_width;
        let prev_h = node.measured_height;
        let measurement_scale = if scale_dimensions_with_zoom {
            viewport.zoom
        } else {
            1.0
        };
        let measure_canvas = canvas(
            |_bounds, _window, _cx| {},
            move |bounds, _: (), window, cx| {
                let w = px(bounds.size.width.as_f32() / measurement_scale);
                let h = px(bounds.size.height.as_f32() / measurement_scale);
                if prev_w != Some(w) || prev_h != Some(h) {
                    measure_state.update(cx, |state, cx| {
                        if let Some(node) = state.get_node_mut(&measure_node_id) {
                            node.measured_width = Some(w);
                            node.measured_height = Some(h);
                        }
                        cx.notify();
                    });
                    cx.notify(entity_id);
                    window.request_animation_frame();
                }
            },
        )
        .size_full()
        .absolute();

        div()
            .id(element_id)
            .absolute()
            .left(px(screen_x))
            .top(px(screen_y))
            // Node box styling on the wrapper so handles align to visual edges
            .when(show_chrome, |el: Stateful<Div>| {
                el.bg(gpui_kit::rgb(node_bg))
                    .border_1()
                    .border_color(gpui_kit::rgb(node_border))
                    .rounded_lg()
                    .shadow_sm()
                    .px_4()
                    .py_2()
            })
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .when(selected && show_selection_chrome, |el: Stateful<Div>| {
                el.border_2().border_color(gpui_kit::rgb(0x3b82f6))
            })
            .when_some(self.on_node_click.clone(), |el: Stateful<Div>, callback| {
                let node_id = node_id.clone();
                let state = state.clone();
                el.on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| {
                        callback(&node_id, state);
                        cx.notify();
                    });
                })
            })
            .when_some(on_node_hover, |el: Stateful<Div>, callback| {
                let node_id = node_id.clone();
                let state = state.clone();
                el.on_hover(move |hovered, _, cx| {
                    state.update(cx, |state, cx| {
                        callback(&node_id, *hovered, state);
                        cx.notify();
                    });
                })
            })
            .on_mouse_down(MouseButton::Left, {
                let node_id = node_id.clone();
                let state = state.clone();
                move |event, _window, cx| {
                    let multi = event.modifiers.platform;
                    let mouse_pos = event.position;

                    state.update(cx, |state, _| {
                        // Don't start node drag if we're connecting
                        if state.connecting.is_some() {
                            return;
                        }

                        // Handle selection
                        if !multi {
                            for n in &mut state.nodes {
                                n.selected = false;
                            }
                        }
                        // Z-index elevation
                        let max_z = state.nodes.iter().map(|n| n.z_index).max().unwrap_or(0);
                        if let Some(n) = state.get_node_mut(&node_id) {
                            n.selected = !n.selected || !multi;
                            if n.selected {
                                n.z_index = max_z + 1;
                            }
                        }

                        // Start drag — collect all selected nodes
                        let mut node_origins = Vec::new();
                        if let Some(n) = state.get_node(&node_id) {
                            if n.selected && n.draggable {
                                for n in &state.nodes {
                                    if n.selected && n.draggable {
                                        node_origins.push((n.id.clone(), n.position));
                                    }
                                }
                            }
                        }

                        if !node_origins.is_empty() {
                            state.push_undo();
                            state.drag_state = Some(DragState {
                                origin_mouse: (mouse_pos.x.as_f32(), mouse_pos.y.as_f32()),
                                node_origins,
                            });
                            for n in &mut state.nodes {
                                if n.selected && n.draggable {
                                    n.dragging = true;
                                }
                            }
                        }
                    });
                }
            })
            .child(content)
            .child(measure_canvas)
            .children(handle_elements)
            .into_any_element()
    }

    /// Render handle dots for a node.
    fn render_handles(
        handles: &[HandleDef],
        node_id: &NodeId,
        state: &Entity<FlowState>,
        is_connecting: bool,
        snap_node_id: Option<&NodeId>,
        default_bg: u32,
        default_border: u32,
    ) -> Vec<AnyElement> {
        let handle_size = 10.0;
        let half = handle_size / 2.0;
        let is_snapped_node = snap_node_id == Some(node_id);

        handles
            .iter()
            .enumerate()
            .map(|(i, handle)| {
                let node_id = node_id.clone();
                let handle_id = handle.id.clone();
                let handle_type = handle.handle_type;
                let handle_position = handle.position;
                let state = state.clone();

                // Highlight: strongly if this is the snapped target, mildly if potential target
                let is_snap_target = is_snapped_node && handle_type == HandleType::Target;
                let is_potential_target = is_connecting && handle_type == HandleType::Target;

                let (bg_color, border_color, size_mult) = if is_snap_target {
                    // Actively snapped — large blue pulse
                    (gpui_kit::rgb(0x3b82f6), gpui_kit::rgb(0x1d4ed8), 1.4)
                } else if is_potential_target {
                    // Valid potential target — subtle blue
                    (gpui_kit::rgb(0x93c5fd), gpui_kit::rgb(0x3b82f6), 1.0)
                } else {
                    (
                        gpui_kit::rgb(default_bg),
                        gpui_kit::rgb(default_border),
                        1.0,
                    )
                };
                let dot_size = handle_size * size_mult;

                let dot = div()
                    .w(px(dot_size))
                    .h(px(dot_size))
                    .rounded_full()
                    .bg(bg_color)
                    .border_1()
                    .border_color(border_color)
                    .cursor(CursorStyle::Crosshair)
                    .flex_shrink_0();

                let container = div()
                    .id(ElementId::Integer(i as u64))
                    .absolute()
                    .flex()
                    .items_center()
                    .justify_center()
                    // Handle mouse down → start connection
                    .on_mouse_down(MouseButton::Left, {
                        let state = state.clone();
                        let node_id = node_id.clone();
                        let handle_id = handle_id.clone();
                        move |event, _window, cx| {
                            let mouse_pos = event.position;
                            state.update(cx, |state, _| {
                                // Find handle center for the from_point
                                let from_point = state
                                    .find_handle_center(&node_id, &handle_id, handle_position)
                                    .unwrap_or((mouse_pos.x.as_f32(), mouse_pos.y.as_f32()));

                                state.connecting = Some(ConnectionDraft {
                                    from_node: node_id.clone(),
                                    from_handle: handle_id.clone(),
                                    from_type: handle_type,
                                    from_position: handle_position,
                                    from_point,
                                    to_point: (mouse_pos.x.as_f32(), mouse_pos.y.as_f32()),
                                    snap_target: None,
                                });
                                // Prevent node drag
                                state.drag_state = None;
                            });
                        }
                    })
                    // Handle mouse up → complete connection if valid
                    .on_mouse_up(MouseButton::Left, {
                        let state = state.clone();
                        let node_id = node_id.clone();
                        let handle_id = handle_id.clone();
                        move |_event, _window, cx| {
                            state.update(cx, |state, _| {
                                if let Some(draft) = state.connecting.take() {
                                    // Build the connection
                                    let (source, target, source_handle, target_handle) =
                                        if draft.from_type == HandleType::Source {
                                            (
                                                draft.from_node.clone(),
                                                node_id.clone(),
                                                draft.from_handle.clone(),
                                                handle_id.clone(),
                                            )
                                        } else {
                                            (
                                                node_id.clone(),
                                                draft.from_node.clone(),
                                                handle_id.clone(),
                                                draft.from_handle.clone(),
                                            )
                                        };

                                    let connection = Connection {
                                        source,
                                        target,
                                        source_handle,
                                        target_handle,
                                    };

                                    if state.is_valid_connection(&connection) {
                                        state.push_undo();
                                        let edge_id: SharedString =
                                            format!("e{}-{}", connection.source, connection.target)
                                                .into();
                                        state.add_edge_from_connection(&connection, edge_id);
                                    }
                                }
                            });
                        }
                    });

                let container = match handle.position {
                    HandlePosition::Left => container
                        .left(px(-half))
                        .top_0()
                        .bottom_0()
                        .w(px(handle_size)),
                    HandlePosition::Right => container
                        .right(px(-half))
                        .top_0()
                        .bottom_0()
                        .w(px(handle_size)),
                    HandlePosition::Top => container
                        .top(px(-half))
                        .left_0()
                        .right_0()
                        .h(px(handle_size)),
                    HandlePosition::Bottom => container
                        .bottom(px(-half))
                        .left_0()
                        .right_0()
                        .h(px(handle_size)),
                };

                container.child(dot).into_any_element()
            })
            .collect()
    }

    /// Default node rendering — just the label content (styling is on the wrapper).
    fn render_default_node(
        &self,
        node: &FlowNode,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        div()
            .min_w(px(80.0))
            .text_sm()
            .text_color(gpui_kit::rgb(0x1a1a1a))
            .child(if node.label.is_empty() {
                node.id.to_string()
            } else {
                node.label.to_string()
            })
            .into_any_element()
    }

    /// Paint the background dot grid.
    fn paint_grid(
        bounds: &Bounds<Pixels>,
        viewport: &Viewport,
        grid_color: u32,
        pattern: BackgroundPattern,
        window: &mut Window,
    ) {
        let color = gpui_kit::rgb(grid_color);
        let spacing = 20.0 * viewport.zoom;

        if spacing < 5.0 {
            return;
        }

        let start_x = viewport.x % spacing;
        let start_y = viewport.y % spacing;
        let bw = bounds.size.width.as_f32();
        let bh = bounds.size.height.as_f32();
        let ox = bounds.origin.x;
        let oy = bounds.origin.y;

        match pattern {
            BackgroundPattern::Dots => {
                let dot_size = px(1.5 * viewport.zoom.min(1.0));
                let half = dot_size / 2.;
                let mut dots = PathBuilder::fill();
                let mut x = start_x;
                while x < bw {
                    let mut y = start_y;
                    while y < bh {
                        let left = ox + px(x) - half;
                        let top = oy + px(y) - half;
                        dots.move_to(Point::new(left, top));
                        dots.line_to(Point::new(left + dot_size, top));
                        dots.line_to(Point::new(left + dot_size, top + dot_size));
                        dots.line_to(Point::new(left, top + dot_size));
                        dots.close();
                        y += spacing;
                    }
                    x += spacing;
                }
                if let Ok(path) = dots.build() {
                    window.paint_path(path, color);
                }
            }
            BackgroundPattern::Lines => {
                let line_w = px(0.5);
                let mut x = start_x;
                while x < bw {
                    let line = Bounds::new(
                        Point::new(ox + px(x), oy),
                        Size {
                            width: line_w,
                            height: bounds.size.height,
                        },
                    );
                    window.paint_quad(gpui_kit::fill(line, color));
                    x += spacing;
                }
            }
            BackgroundPattern::Cross => {
                let line_w = px(0.5);
                // Vertical lines
                let mut x = start_x;
                while x < bw {
                    let line = Bounds::new(
                        Point::new(ox + px(x), oy),
                        Size {
                            width: line_w,
                            height: bounds.size.height,
                        },
                    );
                    window.paint_quad(gpui_kit::fill(line, color));
                    x += spacing;
                }
                // Horizontal lines
                let mut y = start_y;
                while y < bh {
                    let line = Bounds::new(
                        Point::new(ox, oy + px(y)),
                        Size {
                            width: bounds.size.width,
                            height: line_w,
                        },
                    );
                    window.paint_quad(gpui_kit::fill(line, color));
                    y += spacing;
                }
            }
        }
    }

    /// Paint a selection box rectangle.
    fn paint_selection_box(sel: &SelectionBox, window: &mut Window) {
        let x = sel.start.0.min(sel.current.0);
        let y = sel.start.1.min(sel.current.1);
        let w = (sel.start.0 - sel.current.0).abs();
        let h = (sel.start.1 - sel.current.1).abs();

        if w < 1.0 || h < 1.0 {
            return;
        }

        let bounds = Bounds::new(
            Point::new(px(x), px(y)),
            Size {
                width: px(w),
                height: px(h),
            },
        );

        // Semi-transparent blue fill
        window.paint_quad(fill(bounds, gpui_kit::rgba(0x3b82f618)));

        // Blue border
        let border_color: Background = gpui_kit::rgb(0x3b82f6).into();
        // Top
        let top = Bounds::new(
            Point::new(px(x), px(y)),
            Size {
                width: px(w),
                height: px(1.0),
            },
        );
        window.paint_quad(fill(top, border_color.clone()));
        // Bottom
        let bottom = Bounds::new(
            Point::new(px(x), px(y + h - 1.0)),
            Size {
                width: px(w),
                height: px(1.0),
            },
        );
        window.paint_quad(fill(bottom, border_color.clone()));
        // Left
        let left = Bounds::new(
            Point::new(px(x), px(y)),
            Size {
                width: px(1.0),
                height: px(h),
            },
        );
        window.paint_quad(fill(left, border_color.clone()));
        // Right
        let right = Bounds::new(
            Point::new(px(x + w - 1.0), px(y)),
            Size {
                width: px(1.0),
                height: px(h),
            },
        );
        window.paint_quad(fill(right, border_color));
    }

    /// Paint a draft connection line from handle to mouse cursor.
    fn paint_connection_draft(draft: &ConnectionDraft, window: &mut Window) {
        let color: Background = gpui_kit::rgba(0x3b82f680).into();
        let (sx, sy) = draft.from_point;
        let (tx, ty) = draft.to_point;

        let mut builder = PathBuilder::stroke(px(2.0));
        builder.move_to(Point::new(px(sx), px(sy)));

        // Simple bezier toward cursor
        let dx = (tx - sx).abs() * 0.5;
        let (cx1, cy1, cx2, cy2) = match draft.from_position {
            HandlePosition::Right => (sx + dx, sy, tx - dx, ty),
            HandlePosition::Left => (sx - dx, sy, tx + dx, ty),
            HandlePosition::Bottom => (sx, sy + dx, tx, ty - dx),
            HandlePosition::Top => (sx, sy - dx, tx, ty + dx),
        };

        builder.cubic_bezier_to(
            Point::new(px(tx), px(ty)),
            Point::new(px(cx1), px(cy1)),
            Point::new(px(cx2), px(cy2)),
        );

        if let Ok(path) = builder.build() {
            window.paint_path(path, color);
        }
    }
}

impl Render for FlowGraph {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // On second render, edges will have correct node measurements
        // from the first render's measurement canvases.
        let layout_generation = self.state.read(cx).layout_generation;
        if layout_generation != self.last_layout_generation {
            self.last_layout_generation = layout_generation;
            self.fit_done.set(false);
        }
        let fit_ready = if self.fit_padding.is_none() {
            true
        } else {
            visible_nodes_measured(&self.state.read(cx).nodes)
        };
        let fit_pending = self.fit_padding.is_some() && !self.fit_done.get();
        let entity_id = cx.entity_id();
        let window_size = window.viewport_size();
        let win_w = window_size.width.as_f32();
        let win_h = window_size.height.as_f32();
        let cull_margin = 200.0;

        // Read state, extract what we need, then release the borrow
        let (
            viewport,
            is_panning,
            is_connecting,
            snap_node_id,
            connecting_draft,
            selection_box,
            scale_dimensions_with_zoom,
            visible_nodes,
            edge_label_elements,
        ) = {
            let state = self.state.read(cx);
            let viewport = state.viewport;
            let is_panning = state.pan_drag.is_some();
            let is_connecting = state.connecting.is_some();
            let snap_node_id = state
                .connecting
                .as_ref()
                .and_then(|d| d.snap_target.as_ref())
                .map(|t| t.node_id.clone());
            let connecting_draft = state.connecting.clone();
            let selection_box = state.selection_box;
            let scale_dimensions_with_zoom = state.node_dimensions_scale_with_zoom;

            // Build visible node indices
            let mut visible_indices: Vec<usize> = Vec::new();
            for (i, node) in state.nodes.iter().enumerate() {
                if node.hidden {
                    continue;
                }
                let (sx, sy) = viewport.flow_to_screen(node.position);
                let scale = if scale_dimensions_with_zoom {
                    viewport.zoom
                } else {
                    1.0
                };
                let nw = node.measured_width.map(|p| p.as_f32()).unwrap_or(150.0) * scale;
                let nh = node.measured_height.map(|p| p.as_f32()).unwrap_or(50.0) * scale;
                if !fit_pending
                    && (sx + nw < -cull_margin
                        || sx > win_w + cull_margin
                        || sy + nh < -cull_margin
                        || sy > win_h + cull_margin)
                {
                    continue;
                }
                visible_indices.push(i);
            }
            visible_indices.sort_by_key(|&i| state.nodes[i].z_index);

            let visible_nodes: Vec<FlowNode> = visible_indices
                .iter()
                .map(|&i| state.nodes[i].clone())
                .collect();

            // Edge labels
            let bg = self.bg_color;
            let mut edge_label_elements: Vec<AnyElement> = Vec::new();
            for edge in &state.edges {
                if let Some(ref label) = edge.label {
                    if let Some((lx, ly)) = edges::compute_edge_label_position(state, edge) {
                        let label_color = edge.color.unwrap_or(0xb1b1b7);
                        edge_label_elements.push(
                            div()
                                .absolute()
                                .left(px(lx))
                                .top(px(ly))
                                .px_2()
                                .py_0p5()
                                .bg(gpui_kit::rgb(bg))
                                .rounded_sm()
                                .text_xs()
                                .text_color(gpui_kit::rgb(label_color))
                                .child(label.to_string())
                                .into_any_element(),
                        );
                    }
                }
            }

            (
                viewport,
                is_panning,
                is_connecting,
                snap_node_id,
                connecting_draft,
                selection_box,
                scale_dimensions_with_zoom,
                visible_nodes,
                edge_label_elements,
            )
        }; // state borrow ends here

        // Render only visible nodes
        let mut node_elements: Vec<AnyElement> = Vec::with_capacity(visible_nodes.len());
        for node in &visible_nodes {
            node_elements.push(self.render_node(
                node,
                &viewport,
                is_connecting,
                snap_node_id.as_ref(),
                scale_dimensions_with_zoom,
                entity_id,
                window,
                cx,
            ));
        }

        let state_for_canvas = self.state.clone();
        let viewport_for_canvas = viewport;
        let fit_padding = self.fit_padding;
        let fit_done = self.fit_done.clone();
        let bg_color = self.bg_color;
        let grid_color = self.grid_color;
        let bg_pattern = self.bg_pattern;
        let transparent_background = self.transparent_background;
        let show_background_pattern = self.show_background_pattern;
        let show_zoom_controls = self.show_zoom_controls;
        let graph_size = self.graph_size.clone();
        let graph_size_for_canvas = graph_size.clone();
        let state_for_scroll = self.state.clone();
        let state_for_mouse_down = self.state.clone();
        let state_for_mouse_move = self.state.clone();
        let state_for_mouse_up = self.state.clone();
        let state_for_key = self.state.clone();
        let state_for_pinch = self.state.clone();

        let graph = div()
            .id("flow-graph")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .relative()
            .when(!transparent_background, |this| {
                this.bg(gpui_kit::rgb(bg_color))
            })
            .cursor(if is_panning {
                CursorStyle::ClosedHand
            } else if is_connecting {
                CursorStyle::Crosshair
            } else {
                CursorStyle::Arrow
            })
            // Background grid + edge painting layer
            .child(
                canvas(
                    |_bounds, _window, _cx| {},
                    move |bounds, _: (), window, cx| {
                        graph_size_for_canvas
                            .set((bounds.size.width.as_f32(), bounds.size.height.as_f32()));
                        let was_ready = fit_padding.is_none() || fit_done.get();
                        if !was_ready {
                            if fit_ready {
                                if let Some(padding) = fit_padding {
                                    let width = bounds.size.width.as_f32();
                                    let height = bounds.size.height.as_f32();
                                    if width > 0.0 && height > 0.0 {
                                        fit_done.set(true);
                                        state_for_canvas.update(cx, |state, cx| {
                                            state.fit_view(padding, width, height);
                                            cx.notify();
                                        });
                                        cx.notify(entity_id);
                                    }
                                }
                            }
                            // Layout and measurement happen across frames. Keep requesting a
                            // frame until the real container and node dimensions are available.
                            window.request_animation_frame();
                        }
                        if show_background_pattern {
                            Self::paint_grid(
                                &bounds,
                                &viewport_for_canvas,
                                grid_color,
                                bg_pattern,
                                window,
                            );
                        }
                        let state = state_for_canvas.read(cx);
                        edges::paint_edges(state, bounds.origin, window);

                        // Paint draft connection line
                        if let Some(ref draft) = connecting_draft {
                            Self::paint_connection_draft(draft, window);
                        }

                        // Paint selection box
                        if let Some(ref sel) = selection_box {
                            Self::paint_selection_box(sel, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            // Node layer
            .children(node_elements)
            .when(show_zoom_controls, |graph| {
                let state_in = self.state.clone();
                let state_out = self.state.clone();
                let state_fit = self.state.clone();
                let graph_size_in = graph_size.clone();
                let graph_size_out = graph_size.clone();
                let graph_size_fit = graph_size.clone();
                let controls_bg = cx.lb().elevated;
                let controls_border = cx.lb().separator;
                let controls_text = cx.lb().text;
                let entity_id = cx.entity_id();
                graph.child(
                    v_flex()
                        .absolute()
                        .right(px(16.))
                        .bottom(px(16.))
                        .gap(px(4.))
                        .p(px(4.))
                        .rounded(px(10.))
                        .bg(controls_bg)
                        .border_1()
                        .border_color(controls_border)
                        .child(zoom_button("+", controls_text, {
                            move |cx| {
                                let (width, height) = graph_size_in.get();
                                state_in.update(cx, |state, _| state.zoom_in(width, height));
                                cx.notify(entity_id);
                            }
                        }))
                        .child(zoom_button("−", controls_text, {
                            move |cx| {
                                let (width, height) = graph_size_out.get();
                                state_out.update(cx, |state, _| state.zoom_out(width, height));
                                cx.notify(entity_id);
                            }
                        }))
                        .child(zoom_button("↢", controls_text, {
                            let padding = self.fit_padding.unwrap_or(40.);
                            let fit_done = self.fit_done.clone();
                            move |cx| {
                                let (width, height) = graph_size_fit.get();
                                if width <= 0.0 || height <= 0.0 {
                                    return;
                                }
                                state_fit
                                    .update(cx, |state, _| state.fit_view(padding, width, height));
                                fit_done.set(true);
                                cx.notify(entity_id);
                            }
                        })),
                )
            })
            // Edge labels
            .children(edge_label_elements)
            // Mouse down on empty space → start panning, deselect, or edge selection
            .on_mouse_down(MouseButton::Left, {
                let entity_id = entity_id;
                move |event, _window, cx| {
                    let mouse_pos = event.position;
                    state_for_mouse_down.update(cx, |state, _| {
                        // If a node drag or connection was already started, skip
                        if state.drag_state.is_some() || state.connecting.is_some() {
                            return;
                        }

                        // Try edge hit testing
                        let mx = mouse_pos.x.as_f32();
                        let my = mouse_pos.y.as_f32();
                        if let Some(edge_id) = edges::hit_test_edges(state, mx, my, 5.0) {
                            if !event.modifiers.platform {
                                for n in &mut state.nodes {
                                    n.selected = false;
                                }
                                for e in &mut state.edges {
                                    e.selected = false;
                                }
                            }
                            if let Some(edge) = state.edges.iter_mut().find(|e| e.id == edge_id) {
                                edge.selected = true;
                            }
                            return;
                        }

                        // Shift+drag → start box selection
                        if event.modifiers.shift {
                            if !event.modifiers.platform {
                                for n in &mut state.nodes {
                                    n.selected = false;
                                }
                                for e in &mut state.edges {
                                    e.selected = false;
                                }
                            }
                            state.selection_box = Some(SelectionBox {
                                start: (mx, my),
                                current: (mx, my),
                            });
                            return;
                        }

                        // Deselect all nodes and edges
                        if !event.modifiers.platform {
                            for n in &mut state.nodes {
                                n.selected = false;
                            }
                            for e in &mut state.edges {
                                e.selected = false;
                            }
                        }

                        // Start pan drag
                        state.pan_drag = Some(PanDragState {
                            start_mouse: (mx, my),
                            start_viewport: (state.viewport.x, state.viewport.y),
                        });
                    });
                    cx.notify(entity_id);
                }
            });
        graph
            // Global mouse move → handle dragging, panning, or connecting
            .on_mouse_move({
                let entity_id = entity_id;
                move |event, _window, cx| {
                    let mouse_pos = event.position;
                    let mx = mouse_pos.x.as_f32();
                    let my = mouse_pos.y.as_f32();

                    let mut changed = false;

                    state_for_mouse_move.update(cx, |state, _| {
                        // Box selection
                        if let Some(ref mut sel) = state.selection_box {
                            sel.current = (mx, my);
                            // Select nodes whose screen bounds intersect the box
                            let (sx, sy, ex, ey) = (
                                sel.start.0.min(sel.current.0),
                                sel.start.1.min(sel.current.1),
                                sel.start.0.max(sel.current.0),
                                sel.start.1.max(sel.current.1),
                            );
                            let viewport = state.viewport;
                            for node in &mut state.nodes {
                                if node.hidden {
                                    continue;
                                }
                                let (nx, ny) = viewport.flow_to_screen(node.position);
                                let nw = node.measured_width.map(|p| p.as_f32()).unwrap_or(150.0);
                                let nh = node.measured_height.map(|p| p.as_f32()).unwrap_or(40.0);
                                // AABB intersection
                                let intersects = nx < ex && nx + nw > sx && ny < ey && ny + nh > sy;
                                node.selected = intersects;
                            }
                            changed = true;
                        }
                        // Connection dragging with snap-to-handle
                        else if state.connecting.is_some() {
                            // Clone draft to avoid borrow conflict with find_snap_target
                            let mut draft = state.connecting.clone().unwrap();
                            let snap = state.find_snap_target(&draft, mx, my);
                            if let Some(ref target) = snap {
                                draft.to_point = target.point;
                            } else {
                                draft.to_point = (mx, my);
                            }
                            draft.snap_target = snap;
                            state.connecting = Some(draft);
                            changed = true;
                        }
                        // Node dragging
                        else if let Some(ref drag) = state.drag_state {
                            let dx = (mx - drag.origin_mouse.0) / state.viewport.zoom;
                            let dy = (my - drag.origin_mouse.1) / state.viewport.zoom;

                            let origins = drag.node_origins.clone();
                            let snap = state.snap_to_grid;
                            let snap_grid = state.snap_grid;
                            for (node_id, origin) in &origins {
                                let mut new_x = origin.x + dx;
                                let mut new_y = origin.y + dy;

                                if snap {
                                    let (gx, gy) = snap_grid;
                                    new_x = (new_x / gx).round() * gx;
                                    new_y = (new_y / gy).round() * gy;
                                }

                                if let Some(node) = state.get_node_mut(node_id) {
                                    node.position = FlowPoint::new(new_x, new_y);
                                }
                            }
                            changed = true;
                        }
                        // Canvas panning
                        else if let Some(pan) = state.pan_drag {
                            state.viewport.x = pan.start_viewport.0 + (mx - pan.start_mouse.0);
                            state.viewport.y = pan.start_viewport.1 + (my - pan.start_mouse.1);
                            changed = true;
                        }
                    });

                    if changed {
                        cx.notify(entity_id);
                    }
                }
            })
            // Global mouse up → end dragging, panning, or cancel connection
            .on_mouse_up(MouseButton::Left, {
                let entity_id = entity_id;
                move |_event, _window, cx| {
                    let mut changed = false;

                    state_for_mouse_up.update(cx, |state, _| {
                        if state.selection_box.is_some() {
                            state.selection_box = None;
                            changed = true;
                        }
                        if let Some(draft) = state.connecting.take() {
                            if let Some(snap) = draft.snap_target {
                                // Complete the connection
                                let (source, target, source_handle, target_handle) =
                                    if draft.from_type == HandleType::Source {
                                        (
                                            draft.from_node.clone(),
                                            snap.node_id.clone(),
                                            draft.from_handle.clone(),
                                            snap.handle_id.clone(),
                                        )
                                    } else {
                                        (
                                            snap.node_id.clone(),
                                            draft.from_node.clone(),
                                            snap.handle_id.clone(),
                                            draft.from_handle.clone(),
                                        )
                                    };

                                let connection = Connection {
                                    source,
                                    target,
                                    source_handle,
                                    target_handle,
                                };

                                if state.is_valid_connection(&connection) {
                                    state.push_undo();
                                    let edge_id: SharedString =
                                        format!("e{}-{}", connection.source, connection.target)
                                            .into();
                                    state.add_edge_from_connection(&connection, edge_id);
                                }
                            }
                            // else: connection cancelled (no snap target)
                            changed = true;
                        }
                        if state.drag_state.is_some() {
                            state.drag_state = None;
                            for n in &mut state.nodes {
                                n.dragging = false;
                            }
                            changed = true;
                        }
                        if state.pan_drag.is_some() {
                            state.pan_drag = None;
                            changed = true;
                        }
                    });

                    if changed {
                        cx.notify(entity_id);
                    }
                }
            })
            // Keyboard shortcuts (delete, undo/redo)
            .on_key_down({
                let entity_id = entity_id;
                let focus = self.focus_handle.clone();
                move |event: &KeyDownEvent, window, cx| {
                    let key: &str = event.keystroke.key.as_ref();

                    // Only handle destructive keys (delete/backspace) when the
                    // flow graph itself is focused — not when a child element
                    // (like an Input inside a node) has focus.
                    let graph_focused = focus.is_focused(window);

                    // Undo: Cmd+Z (always allowed)
                    if key == "z"
                        && event.keystroke.modifiers.platform
                        && !event.keystroke.modifiers.shift
                    {
                        state_for_key.update(cx, |state, _| {
                            state.undo();
                        });
                        cx.notify(entity_id);
                        return;
                    }
                    // Redo: Cmd+Shift+Z
                    if key == "z"
                        && event.keystroke.modifiers.platform
                        && event.keystroke.modifiers.shift
                    {
                        state_for_key.update(cx, |state, _| {
                            state.redo();
                        });
                        cx.notify(entity_id);
                        return;
                    }

                    // Select all: Cmd+A
                    if key == "a" && event.keystroke.modifiers.platform && graph_focused {
                        state_for_key.update(cx, |state, _| {
                            state.select_all();
                        });
                        cx.notify(entity_id);
                        return;
                    }

                    if (key == "backspace" || key == "delete") && graph_focused {
                        state_for_key.update(cx, |state, _| {
                            state.push_undo();
                            // Collect IDs of selected deletable nodes
                            let node_ids_to_remove: Vec<NodeId> = state
                                .nodes
                                .iter()
                                .filter(|n| n.selected && n.deletable)
                                .map(|n| n.id.clone())
                                .collect();

                            // Remove edges connected to deleted nodes + selected edges
                            state.edges.retain(|e| {
                                let connected_to_removed = node_ids_to_remove.contains(&e.source)
                                    || node_ids_to_remove.contains(&e.target);
                                let selected_and_deletable = e.selected && e.deletable;
                                !connected_to_removed && !selected_and_deletable
                            });

                            // Remove selected nodes
                            state.nodes.retain(|n| !node_ids_to_remove.contains(&n.id));
                            if !node_ids_to_remove.is_empty() {
                                state.rebuild_lookup();
                            }
                        });
                        cx.notify(entity_id);
                    }
                }
            })
            // Scroll to zoom / pan
            .on_scroll_wheel({
                move |event, _window, cx| {
                    let delta = event.delta.pixel_delta(px(20.0));
                    let mouse_pos = event.position;

                    if event.modifiers.platform || event.modifiers.control {
                        // Zoom towards mouse
                        let zoom_delta = -delta.y.as_f32() * 0.01;
                        state_for_scroll.update(cx, |state, _| {
                            let old_zoom = state.viewport.zoom;
                            let new_zoom =
                                (old_zoom + zoom_delta).clamp(state.min_zoom, state.max_zoom);
                            let mx = mouse_pos.x.as_f32();
                            let my = mouse_pos.y.as_f32();
                            state.viewport.x = mx - (mx - state.viewport.x) * (new_zoom / old_zoom);
                            state.viewport.y = my - (my - state.viewport.y) * (new_zoom / old_zoom);
                            state.viewport.zoom = new_zoom;
                        });
                    } else {
                        // Pan
                        state_for_scroll.update(cx, |state, _| {
                            state.viewport.x += delta.x.as_f32();
                            state.viewport.y += delta.y.as_f32();
                        });
                    }

                    cx.notify(entity_id);
                }
            })
            // Pinch to zoom (macOS trackpad / Linux Wayland)
            .on_pinch({
                move |event, _window, cx| {
                    let mouse_pos = event.position;
                    let zoom_delta = event.delta;
                    state_for_pinch.update(cx, |state, _| {
                        let old_zoom = state.viewport.zoom;
                        let new_zoom =
                            (old_zoom * (1.0 + zoom_delta)).clamp(state.min_zoom, state.max_zoom);
                        let mx = mouse_pos.x.as_f32();
                        let my = mouse_pos.y.as_f32();
                        state.viewport.x = mx - (mx - state.viewport.x) * (new_zoom / old_zoom);
                        state.viewport.y = my - (my - state.viewport.y) * (new_zoom / old_zoom);
                        state.viewport.zoom = new_zoom;
                    });
                    cx.notify(entity_id);
                }
            })
    }
}

fn zoom_button(
    label: &'static str,
    text_color: Hsla,
    on_press: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(label))
        .w(px(30.))
        .h(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor(CursorStyle::PointingHand)
        .text_size(px(16.))
        .text_color(text_color)
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            on_press(cx);
        })
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::visible_nodes_measured;
    use crate::ui::flow::types::FlowNode;

    #[test]
    fn fitting_waits_for_visible_node_measurements() {
        assert!(!visible_nodes_measured(&[FlowNode::new("a", 0., 0.)]));
        assert!(visible_nodes_measured(&[
            FlowNode::new("a", 0., 0.).size(80., 32.)
        ]));

        let mut hidden = FlowNode::new("hidden", 0., 0.);
        hidden.hidden = true;
        assert!(visible_nodes_measured(&[hidden]));
    }
}
