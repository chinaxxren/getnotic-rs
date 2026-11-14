//! A cross-reference graph built only from audio and text notes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Subscription, Window, div, px, rgb,
};

use super::Page;
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::flow::{EdgeType, FlowEdge, FlowGraph, FlowNode, FlowState};

#[derive(Clone)]
pub(super) struct NoteSource {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) content: String,
    pub(super) kind: &'static str,
    pub(super) links: Vec<String>,
}

pub(super) fn push_unique_text(parts: &mut Vec<String>, value: String) {
    if !value.trim().is_empty()
        && !parts
            .iter()
            .any(|part| part.split_whitespace().eq(value.split_whitespace()))
    {
        parts.push(value);
    }
}

#[derive(Clone)]
struct GraphGroup {
    title: String,
    ids: HashSet<String>,
    relations: usize,
}

const OVERVIEW_NODE_LIMIT: usize = 120;
const MAX_EGO_DEPTH: u8 = 3;

pub struct WikiPageView {
    data: Entity<AppData>,
    search: Entity<InputState>,
    sources: Vec<NoteSource>,
    visible_sources: Vec<NoteSource>,
    groups: Vec<GraphGroup>,
    active_group: Option<usize>,
    ego_center: Option<String>,
    ego_depth: u8,
    show_unlinked: bool,
    show_arrows: bool,
    show_audio: bool,
    show_text: bool,
    detail_level: u8,
    graph_state: Entity<FlowState>,
    label_visibility: Rc<RefCell<HashMap<String, ((f32, f32, f32, f32), bool)>>>,
    loaded_revision: u64,
    error: Option<String>,
    _graph: Entity<FlowGraph>,
    _subscriptions: Vec<Subscription>,
}

impl WikiPageView {
    pub fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(getnotic_i18n::tr("Search Knowledge Graph"))
        });
        let (sources, error) = load_sources(&data, cx);
        let groups = graph_groups(&sources);
        let (nodes, edges) = graph_layout(&sources);
        let graph_state = cx.new(|_| {
            let mut state = FlowState::new(nodes, edges);
            state.min_zoom = 0.1;
            state
        });
        let graph_state_for_view = graph_state.clone();
        let label_visibility = Rc::new(RefCell::new(HashMap::new()));
        let labels_for_renderer = label_visibility.clone();
        let graph = cx.new(|cx| {
            FlowGraph::new(graph_state_for_view, cx)
                .no_node_chrome()
                .no_selection_chrome()
                .no_handles()
                .fit_view_on_mount(48.)
                .transparent_background()
                .no_background_pattern()
                .show_zoom_controls()
                .on_node_click(|id, state| focus_graph_node(id.as_ref(), state))
                .on_node_hover(|id, hovered, state| focus_graph_hover(id.as_ref(), hovered, state))
                .default_renderer(move |node, _, cx| {
                    let dark = cx.lb().dark;
                    let audio = node.node_type.as_deref() == Some("audio");
                    let (dot, foreground) = if audio && dark {
                        (0x52b788, 0xe4e7ec)
                    } else if audio {
                        (0x29946b, 0x39424e)
                    } else if dark {
                        (0x6ea8fe, 0xe4e7ec)
                    } else {
                        (0x3978d4, 0x39424e)
                    };
                    let diameter = node
                        .measured_width
                        .map(|width| width.as_f32())
                        .unwrap_or(10.);
                    let label_side = labels_for_renderer.borrow().get(node.id.as_ref()).copied();
                    let label = if let Some((_, label_on_left)) = label_side {
                        let label = div()
                            .absolute()
                            .top(px(-5.))
                            .w(px(132.))
                            .px(px(5.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(gpui_kit::rgba(if dark { 0x17191ed9 } else { 0xfffffff0 }))
                            .truncate()
                            .text_color(rgb(if node.selected {
                                if dark { 0x93c5fd } else { 0x1d5fbf }
                            } else {
                                foreground
                            }))
                            .text_size(ty::SECONDARY)
                            .font_weight(if node.selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .child(node.label.clone());
                        if label_on_left {
                            label.right(px(diameter + 8.))
                        } else {
                            label.left(px(diameter + 8.))
                        }
                    } else {
                        div()
                    };
                    div()
                        .relative()
                        .size(px(diameter))
                        .when(node.selected, |this| {
                            this.border_2()
                                .border_color(rgb(if dark { 0x93c5fd } else { 0x1d5fbf }))
                                .rounded_full()
                        })
                        .child(
                            div()
                                .absolute()
                                .size(px(diameter))
                                .rounded_full()
                                .bg(rgb(dot)),
                        )
                        .child(label)
                        .into_any_element()
                })
        });
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter(&input.read(cx).value(), cx);
                }
            }),
            cx.observe(&data, |this, _, cx| {
                let data = this.data.read(cx);
                if data.section == crate::state::Section::Wiki
                    && data.revision != this.loaded_revision
                {
                    this.refresh(cx);
                }
            }),
            cx.observe(&graph_state, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            data,
            search,
            visible_sources: sources.clone(),
            sources,
            groups,
            active_group: None,
            ego_center: None,
            ego_depth: 1,
            show_unlinked: true,
            show_arrows: true,
            show_audio: true,
            show_text: true,
            detail_level: 2,
            graph_state,
            label_visibility,
            loaded_revision: 0,
            error,
            _graph: graph,
            _subscriptions: subscriptions,
        };
        this.loaded_revision = this.data.read(cx).revision;
        this.filter("", cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let (sources, error) = load_sources(&self.data, cx);
        self.sources = sources;
        self.groups = graph_groups(&self.sources);
        self.active_group = None;
        self.ego_center = None;
        self.ego_depth = 1;
        self.error = error;
        let (nodes, edges) = graph_layout(&self.sources);
        let show_arrows = self.show_arrows;
        self.graph_state.update(cx, |state, _| {
            state.set_nodes(nodes);
            let mut edges = edges;
            for edge in &mut edges {
                edge.arrowhead = show_arrows;
            }
            state.set_edges(edges);
        });
        self.loaded_revision = self.data.read(cx).revision;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
    }

    fn set_group(&mut self, group: Option<usize>, cx: &mut Context<Self>) {
        self.active_group = group;
        self.ego_center = None;
        self.ego_depth = 1;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
        let nodes = self.graph_state.read(cx).nodes.clone();
        self.graph_state
            .update(cx, |state, _| state.set_nodes(nodes));
    }

    fn set_ego(&mut self, center: Option<String>, cx: &mut Context<Self>) {
        self.ego_center = center;
        self.active_group = None;
        self.ego_depth = 1;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
        let nodes = self.graph_state.read(cx).nodes.clone();
        self.graph_state
            .update(cx, |state, _| state.set_nodes(nodes));
    }

    fn expand_ego(&mut self, cx: &mut Context<Self>) {
        if self.ego_center.is_none() || self.ego_depth >= MAX_EGO_DEPTH {
            return;
        }
        self.ego_depth += 1;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
        let nodes = self.graph_state.read(cx).nodes.clone();
        self.graph_state
            .update(cx, |state, _| state.set_nodes(nodes));
    }

    fn toggle_unlinked(&mut self, cx: &mut Context<Self>) {
        self.show_unlinked = !self.show_unlinked;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
        let nodes = self.graph_state.read(cx).nodes.clone();
        self.graph_state
            .update(cx, |state, _| state.set_nodes(nodes));
    }

    fn toggle_arrows(&mut self, cx: &mut Context<Self>) {
        self.show_arrows = !self.show_arrows;
        self.graph_state.update(cx, |state, _| {
            for edge in &mut state.edges {
                edge.arrowhead = self.show_arrows;
            }
        });
        cx.notify();
    }

    fn toggle_kind(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        match kind {
            "audio" => self.show_audio = !self.show_audio,
            "text" => self.show_text = !self.show_text,
            _ => return,
        }
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
        let nodes = self.graph_state.read(cx).nodes.clone();
        self.graph_state
            .update(cx, |state, _| state.set_nodes(nodes));
    }

    fn set_detail_level(&mut self, level: u8, cx: &mut Context<Self>) {
        self.detail_level = level.min(3);
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
        let nodes = self.graph_state.read(cx).nodes.clone();
        self.graph_state
            .update(cx, |state, _| state.set_nodes(nodes));
    }

    fn filter(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_lowercase();
        let relationships =
            graph_display_relationships(&self.sources, &graph_relationships(&self.sources));
        let detailed = graph_detail_visible(
            &self.sources,
            &relationships,
            self.detail_level,
            self.show_unlinked,
        );
        let ego_ids = self
            .ego_center
            .as_deref()
            .map(|center| graph_ego_visible(&self.sources, &relationships, center, self.ego_depth));
        let linked: HashSet<&str> = relationships
            .iter()
            .flat_map(|(left, right)| {
                [
                    self.sources[*left].id.as_str(),
                    self.sources[*right].id.as_str(),
                ]
            })
            .collect();
        self.visible_sources = self
            .sources
            .iter()
            .filter(|source| {
                let in_group = self
                    .active_group
                    .and_then(|index| self.groups.get(index))
                    .is_none_or(|group| group.ids.contains(&source.id));
                let in_ego = ego_ids.as_ref().is_none_or(|ids| ids.contains(&source.id));
                let included = self.ego_center.is_some()
                    || self.show_unlinked
                    || linked.contains(source.id.as_str());
                let in_detail = self.ego_center.is_some()
                    || self.detail_level >= 3
                    || detailed.contains(&source.id);
                let in_kind = (source.kind == "audio" && self.show_audio)
                    || (source.kind == "text" && self.show_text);
                in_group
                    && in_ego
                    && included
                    && in_detail
                    && in_kind
                    && (query.is_empty()
                        || source.title.to_lowercase().contains(&query)
                        || source.content.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        if query.is_empty()
            && self.ego_center.is_none()
            && self.detail_level < 3
            && self.visible_sources.len() > OVERVIEW_NODE_LIMIT
        {
            let visible_ids = graph_overview_visible(
                &self.sources,
                &relationships,
                &self.visible_sources,
                OVERVIEW_NODE_LIMIT,
            );
            self.visible_sources
                .retain(|source| visible_ids.contains(&source.id));
        }
        let (layout_nodes, _) = graph_layout(&self.visible_sources);
        let positions = layout_nodes
            .into_iter()
            .map(|node| (node.id.to_string(), node.position))
            .collect::<HashMap<_, _>>();
        self.graph_state.update(cx, |state, _| {
            let visible: HashSet<&str> = self
                .visible_sources
                .iter()
                .map(|source| source.id.as_str())
                .collect();
            for node in &mut state.nodes {
                node.hidden = !visible.contains(node.id.as_ref());
                if let Some(position) = positions.get(node.id.as_ref()) {
                    node.position = *position;
                }
            }
            for edge in &mut state.edges {
                edge.hidden = !visible.contains(edge.source.as_ref())
                    || !visible.contains(edge.target.as_ref());
            }
        });
        cx.notify();
    }
}

pub(super) fn load_sources(data: &Entity<AppData>, cx: &App) -> (Vec<NoteSource>, Option<String>) {
    let data = data.read(cx);
    let mut sources = Vec::new();
    let mut error = None;

    match getnotic_document_core::store::Store::open() {
        Ok(mut store) => {
            sources.extend(store.search_entries().into_iter().map(|entry| {
                let title = entry.title;
                let content = format!("{title}\n\n{}", entry.body);
                NoteSource {
                    id: format!("note:{}", entry.id),
                    title,
                    content,
                    kind: "text",
                    links: entry
                        .links
                        .into_iter()
                        .filter_map(|link| {
                            (!link.target.is_empty()).then(|| format!("note:{}", link.target))
                        })
                        .collect(),
                }
            }));
        }
        Err(err) => error = Some(format!("Could not load text notes: {err:#}")),
    }

    match data.library.list_meetings() {
        Ok(meetings) => {
            for meeting in meetings {
                let mut parts = vec![meeting.title.clone()];
                if let Ok(Some(summary)) = data.library.summary(&meeting) {
                    push_unique_text(&mut parts, summary);
                }
                if let Ok(Some(transcript)) = data.library.official_transcript(&meeting) {
                    push_unique_text(&mut parts, transcript);
                }
                if let Ok(Some(transcript)) = data.library.transcript(&meeting) {
                    if !transcript.segments.is_empty() {
                        push_unique_text(&mut parts, transcript.markdown());
                    }
                }
                if let Ok(notes) = data.library.notes(&meeting) {
                    push_unique_text(&mut parts, notes);
                }
                if parts.len() == 1 {
                    continue;
                }
                sources.push(NoteSource {
                    id: format!("audio:{}", meeting.id),
                    title: meeting.title,
                    content: parts.join("\n\n"),
                    kind: "audio",
                    links: Vec::new(),
                });
            }
        }
        Err(err) => error = Some(format!("Could not load audio notes: {err:#}")),
    }
    (sources, error)
}

pub(super) fn graph_relationships(sources: &[NoteSource]) -> Vec<(usize, usize)> {
    let mut relationships = Vec::new();
    let mut unique_edges = HashSet::new();
    let normalized_content = sources
        .iter()
        .map(|source| source.content.to_lowercase())
        .collect::<Vec<_>>();
    let normalized_titles = sources
        .iter()
        .map(|source| source.title.trim().to_lowercase())
        .collect::<Vec<_>>();
    let mut mentions = Vec::new();
    let mut mention_count = vec![0usize; sources.len()];
    for (source_ix, source) in sources.iter().enumerate() {
        for (target_ix, target) in sources.iter().enumerate().skip(source_ix + 1) {
            let explicit = source.links.iter().any(|id| id == &target.id)
                || target.links.iter().any(|id| id == &source.id);
            if explicit && unique_edges.insert((source_ix, target_ix)) {
                relationships.push((source_ix, target_ix));
            }
        }
        for target_ix in 0..sources.len() {
            if source_ix != target_ix
                && title_mentioned(
                    &normalized_content[source_ix],
                    &normalized_titles[target_ix],
                )
            {
                mention_count[target_ix] += 1;
                mentions.push((source_ix, target_ix));
            }
        }
    }
    let common_title_limit = (sources.len() / 12).clamp(3, 8);
    let mut per_source = vec![0usize; sources.len()];
    for (source, target) in mentions {
        if mention_count[target] <= common_title_limit
            && per_source[source] < 3
            && unique_edges.insert((source.min(target), source.max(target)))
        {
            relationships.push((source, target));
            per_source[source] += 1;
        }
    }

    relationships
}

/// Keep all explicit links, but cap inferred title-mention links so a common
/// phrase cannot turn the overview into a hairball.
fn graph_display_relationships(
    sources: &[NoteSource],
    relationships: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mut inferred_degree = vec![0usize; sources.len()];
    let mut display = Vec::with_capacity(relationships.len());
    for &(left, right) in relationships {
        let explicit = sources[left]
            .links
            .iter()
            .any(|id| id == &sources[right].id)
            || sources[right]
                .links
                .iter()
                .any(|id| id == &sources[left].id);
        if explicit || (inferred_degree[left] < 3 && inferred_degree[right] < 3) {
            display.push((left, right));
            if !explicit {
                inferred_degree[left] += 1;
                inferred_degree[right] += 1;
            }
        }
    }
    display
}

fn graph_ego_visible(
    sources: &[NoteSource],
    relationships: &[(usize, usize)],
    center: &str,
    depth: u8,
) -> HashSet<String> {
    let Some(root) = sources.iter().position(|source| source.id == center) else {
        return HashSet::new();
    };
    let mut adjacency = vec![Vec::new(); sources.len()];
    for &(left, right) in relationships {
        adjacency[left].push(right);
        adjacency[right].push(left);
    }
    let mut distance = vec![usize::MAX; sources.len()];
    let mut queue = vec![root];
    distance[root] = 0;
    let mut cursor = 0;
    while cursor < queue.len() {
        let node = queue[cursor];
        cursor += 1;
        if distance[node] >= depth as usize {
            continue;
        }
        for &neighbor in &adjacency[node] {
            if distance[neighbor] == usize::MAX {
                distance[neighbor] = distance[node] + 1;
                queue.push(neighbor);
            }
        }
    }
    sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            (distance[index] <= depth as usize).then(|| source.id.clone())
        })
        .collect()
}

fn graph_overview_visible(
    sources: &[NoteSource],
    relationships: &[(usize, usize)],
    candidates: &[NoteSource],
    limit: usize,
) -> HashSet<String> {
    let mut degree = vec![0usize; sources.len()];
    let mut explicit = vec![0usize; sources.len()];
    for &(left, right) in relationships {
        degree[left] += 1;
        degree[right] += 1;
        if sources[left]
            .links
            .iter()
            .any(|id| id == &sources[right].id)
            || sources[right]
                .links
                .iter()
                .any(|id| id == &sources[left].id)
        {
            explicit[left] += 1;
            explicit[right] += 1;
        }
    }
    let candidate_ids = candidates
        .iter()
        .map(|source| source.id.as_str())
        .collect::<HashSet<_>>();
    let mut ranked = sources
        .iter()
        .enumerate()
        .filter(|(_, source)| candidate_ids.contains(source.id.as_str()))
        .collect::<Vec<_>>();
    ranked.sort_by(|(left_index, left), (right_index, right)| {
        (degree[*right_index] * 2 + explicit[*right_index])
            .cmp(&(degree[*left_index] * 2 + explicit[*left_index]))
            .then_with(|| left.title.cmp(&right.title))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, source)| source.id.clone())
        .collect()
}

fn graph_groups(sources: &[NoteSource]) -> Vec<GraphGroup> {
    let relationships = graph_display_relationships(sources, &graph_relationships(sources));
    if sources.is_empty() {
        return Vec::new();
    }

    let communities = louvain_communities(sources.len(), &relationships);
    let mut members = vec![Vec::new(); communities.iter().copied().max().unwrap_or(0) + 1];
    let mut degrees = vec![0; sources.len()];
    for &(left, right) in &relationships {
        degrees[left] += 1;
        degrees[right] += 1;
    }
    for (index, &community) in communities.iter().enumerate() {
        members[community].push(index);
    }

    let mut unlinked = Vec::new();
    let mut groups = Vec::new();
    for community in members {
        if community.iter().all(|&index| degrees[index] == 0) {
            unlinked.extend(community);
            continue;
        }
        let representative = *community
            .iter()
            .max_by_key(|&&index| (degrees[index], std::cmp::Reverse(index)))
            .unwrap();
        let relations = relationships
            .iter()
            .filter(|&&(left, right)| {
                communities[left] == communities[representative]
                    && communities[right] == communities[representative]
            })
            .count();
        groups.push(GraphGroup {
            title: sources[representative].title.clone(),
            ids: community
                .into_iter()
                .map(|index| sources[index].id.clone())
                .collect(),
            relations,
        });
    }
    if !unlinked.is_empty() {
        groups.push(GraphGroup {
            title: getnotic_i18n::tr("Unlinked notes").to_owned(),
            ids: unlinked
                .into_iter()
                .map(|index| sources[index].id.clone())
                .collect(),
            relations: 0,
        });
    }
    groups.sort_by(|left, right| {
        right
            .ids
            .len()
            .cmp(&left.ids.len())
            .then_with(|| left.title.cmp(&right.title))
    });
    groups
}

fn louvain_communities(node_count: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut weights = vec![std::collections::BTreeMap::new(); node_count];
    for &(left, right) in edges {
        *weights[left].entry(right).or_insert(0.0f32) += 1.;
        *weights[right].entry(left).or_insert(0.0f32) += 1.;
    }
    let mut inner = vec![0.0f32; node_count];
    let mut membership = (0..node_count).collect::<Vec<_>>();
    loop {
        let size = weights.len();
        let degree = weights
            .iter()
            .enumerate()
            .map(|(index, row)| row.values().sum::<f32>() + 2. * inner[index])
            .collect::<Vec<_>>();
        let total = degree.iter().sum::<f32>();
        if total == 0. {
            break;
        }
        let mut community = (0..size).collect::<Vec<_>>();
        let mut total_degree = degree.clone();
        let mut moved_any = false;
        for _ in 0..32 {
            let mut moved = false;
            for node in 0..size {
                let own = community[node];
                let mut links = std::collections::BTreeMap::<usize, f32>::new();
                for (&neighbor, &weight) in &weights[node] {
                    *links.entry(community[neighbor]).or_default() += weight;
                }
                total_degree[own] -= degree[node];
                let mut best = own;
                let mut best_gain = links.get(&own).copied().unwrap_or(0.)
                    - total_degree[own] * degree[node] / total;
                for (&candidate, &weight) in &links {
                    let gain = weight - total_degree[candidate] * degree[node] / total;
                    if gain > best_gain + 1e-9 {
                        best = candidate;
                        best_gain = gain;
                    }
                }
                total_degree[best] += degree[node];
                if best != own {
                    community[node] = best;
                    moved = true;
                    moved_any = true;
                }
            }
            if !moved {
                break;
            }
        }
        if !moved_any {
            break;
        }

        let mut renumber = std::collections::BTreeMap::new();
        for &group in &community {
            let next = renumber.len();
            renumber.entry(group).or_insert(next);
        }
        let mut next_weights = vec![std::collections::BTreeMap::new(); renumber.len()];
        let mut next_inner = vec![0.0f32; renumber.len()];
        for node in 0..size {
            let group = renumber[&community[node]];
            next_inner[group] += inner[node];
            for (&neighbor, &weight) in &weights[node] {
                let other_group = renumber[&community[neighbor]];
                if group == other_group {
                    next_inner[group] += weight / 2.;
                } else {
                    *next_weights[group].entry(other_group).or_insert(0.) += weight;
                }
            }
        }
        for group in &mut membership {
            *group = renumber[&community[*group]];
        }
        weights = next_weights;
        inner = next_inner;
        if renumber.len() == size {
            break;
        }
    }
    membership
}

fn graph_layout(sources: &[NoteSource]) -> (Vec<FlowNode>, Vec<FlowEdge>) {
    let relationships = graph_relationships(sources);
    let relationships = graph_display_relationships(sources, &relationships);

    let positions = clustered_layout(sources.len(), &relationships);
    let mut degree = vec![0usize; sources.len()];
    for &(source, target) in &relationships {
        degree[source] += 1;
        degree[target] += 1;
    }
    let nodes = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let diameter = (8. + (degree[index] as f32).sqrt() * 2.).min(16.);
            let mut node = FlowNode::new(source.id.clone(), positions[index].0, positions[index].1)
                .label(source.title.clone())
                .node_type(source.kind)
                .size(diameter, diameter);
            node.draggable = true;
            node
        })
        .collect::<Vec<_>>();
    let edges = relationships
        .into_iter()
        .enumerate()
        .map(|(index, (source, target))| {
            let mut edge = FlowEdge::new(
                format!("note-link-{index}"),
                sources[source].id.clone(),
                sources[target].id.clone(),
            )
            .edge_type(EdgeType::Bezier { curvature: 0.18 })
            .stroke_width(1.)
            .stroke_opacity(0.18)
            .arrowhead(true);
            edge.selectable = false;
            edge.deletable = false;
            edge
        })
        .collect();
    (nodes, edges)
}

fn graph_detail_visible(
    sources: &[NoteSource],
    relationships: &[(usize, usize)],
    level: u8,
    show_unlinked: bool,
) -> HashSet<String> {
    if level >= 3 {
        return sources.iter().map(|source| source.id.clone()).collect();
    }
    let mut adjacency = vec![Vec::new(); sources.len()];
    for &(left, right) in relationships {
        adjacency[left].push(right);
        adjacency[right].push(left);
    }
    let index_by_id = sources
        .iter()
        .enumerate()
        .map(|(index, source)| (source.id.as_str(), index))
        .collect::<HashMap<_, _>>();
    let roots = graph_groups(sources)
        .into_iter()
        .filter(|group| group.relations > 0)
        .filter_map(|group| {
            group
                .ids
                .iter()
                .filter_map(|id| index_by_id.get(id.as_str()).copied())
                .max_by_key(|&index| (adjacency[index].len(), std::cmp::Reverse(index)))
        })
        .collect::<Vec<_>>();
    let mut distance = vec![usize::MAX; sources.len()];
    let mut queue = Vec::new();
    for root in roots {
        distance[root] = 0;
        queue.push(root);
    }
    let mut cursor = 0;
    while cursor < queue.len() {
        let node = queue[cursor];
        cursor += 1;
        if distance[node] >= level as usize {
            continue;
        }
        for &neighbor in &adjacency[node] {
            if distance[neighbor] == usize::MAX {
                distance[neighbor] = distance[node] + 1;
                queue.push(neighbor);
            }
        }
    }
    sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            let is_unlinked = adjacency[index].is_empty();
            ((distance[index] <= level as usize && !is_unlinked)
                || (level >= 3 && show_unlinked && is_unlinked))
                .then(|| source.id.clone())
        })
        .collect()
}

pub(super) fn title_mentioned(content: &str, title: &str) -> bool {
    let title = title.trim();
    let char_count = title.chars().count();
    if title.is_empty()
        || (title.is_ascii() && char_count < 4)
        || (!title.is_ascii() && char_count < 2)
    {
        return false;
    }
    let content_lower = content.to_lowercase();
    let title_lower = title.to_lowercase();
    if !title.is_ascii() {
        return content_lower.contains(&title_lower);
    }
    content_lower.match_indices(&title_lower).any(|(start, _)| {
        let before_ok = content_lower[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric() && ch != '_');
        let end = start + title_lower.len();
        let after_ok = content_lower[end..]
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_alphanumeric() && ch != '_');
        before_ok && after_ok
    })
}

fn tree_layout(node_count: usize, edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    if node_count <= 1 {
        return vec![(0., 0.); node_count];
    }
    if edges.is_empty() {
        let columns = (node_count as f32).sqrt().ceil() as usize;
        return (0..node_count)
            .map(|index| {
                (
                    (index % columns) as f32 * 190.,
                    (index / columns) as f32 * 110.,
                )
            })
            .collect();
    }

    let mut adjacency = vec![Vec::new(); node_count];
    for &(left, right) in edges {
        adjacency[left].push(right);
        adjacency[right].push(left);
    }
    let mut points = vec![(0., 0.); node_count];
    let mut headings = vec![0.; node_count];
    let mut visited = vec![false; node_count];
    let mut roots = (0..node_count).collect::<Vec<_>>();
    roots.sort_by_key(|&index| (std::cmp::Reverse(adjacency[index].len()), index));
    let mut offset_x = 0.;
    for root in roots {
        if visited[root] {
            continue;
        }
        points[root].0 = offset_x;
        visited[root] = true;
        let mut queue = vec![root];
        let mut cursor = 0;
        while cursor < queue.len() {
            let parent = queue[cursor];
            let mut children = adjacency[parent]
                .iter()
                .copied()
                .filter(|&child| !visited[child])
                .collect::<Vec<_>>();
            children.sort_unstable();
            let child_count = children.len();
            for (index, child) in children.into_iter().enumerate() {
                visited[child] = true;
                let heading = if parent == root {
                    index as f32 * 2.399_963_1
                } else if child_count == 1 {
                    headings[parent]
                } else {
                    headings[parent] + (index as f32 / (child_count - 1) as f32 - 0.5) * 1.5
                };
                let distance = 160. + (child_count.saturating_sub(1).min(8) as f32 * 10.);
                points[child] = (
                    points[parent].0 + heading.cos() * distance,
                    points[parent].1 + heading.sin() * distance,
                );
                headings[child] = heading;
                queue.push(child);
            }
            cursor += 1;
        }
        let min_x = queue
            .iter()
            .map(|&node| points[node].0)
            .fold(f32::INFINITY, f32::min);
        let max_x = queue
            .iter()
            .map(|&node| points[node].0)
            .fold(f32::NEG_INFINITY, f32::max);
        for &node in &queue {
            points[node].0 += offset_x - min_x;
        }
        offset_x += max_x - min_x + 240.;
    }

    let min_x = points
        .iter()
        .map(|point| point.0)
        .fold(f32::INFINITY, f32::min);
    let min_y = points
        .iter()
        .map(|point| point.1)
        .fold(f32::INFINITY, f32::min);
    points
        .into_iter()
        .map(|(x, y)| (x - min_x, y - min_y))
        .collect()
}

fn weknora_component_layout(node_count: usize, edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    let mut points = tree_layout(node_count, edges);
    if node_count < 2 {
        return points;
    }

    let mut degree = vec![0usize; node_count];
    for &(left, right) in edges {
        degree[left] += 1;
        degree[right] += 1;
    }
    let mut temperature = 28.;
    for _ in 0..80 {
        let mut dx = vec![0.; node_count];
        let mut dy = vec![0.; node_count];
        for left in 0..node_count {
            for right in left + 1..node_count {
                let mut vx = points[left].0 - points[right].0;
                let mut vy = points[left].1 - points[right].1;
                let raw_distance = (vx * vx + vy * vy).sqrt();
                let distance = raw_distance.max(1.);
                if raw_distance < 1. {
                    vx = 1.;
                    vy = 0.;
                }
                let force = 18_000. / (distance * distance).max(100.);
                dx[left] += vx / distance * force;
                dy[left] += vy / distance * force;
                dx[right] -= vx / distance * force;
                dy[right] -= vy / distance * force;
            }
        }
        for &(source, target) in edges {
            let vx = points[target].0 - points[source].0;
            let vy = points[target].1 - points[source].1;
            let distance = (vx * vx + vy * vy).sqrt().max(1.);
            let force = (distance - 180.) * 0.012
                / (degree[source].min(degree[target]).max(1) as f32).sqrt();
            dx[source] += vx / distance * force;
            dy[source] += vy / distance * force;
            dx[target] -= vx / distance * force;
            dy[target] -= vy / distance * force;
        }
        for node in 0..node_count {
            let magnitude = (dx[node] * dx[node] + dy[node] * dy[node]).sqrt().max(1.);
            let step = magnitude.min(temperature);
            points[node].0 += dx[node] / magnitude * step;
            points[node].1 += dy[node] / magnitude * step;
        }
        temperature *= 0.95;
    }

    for _ in 0..3 {
        for left in 0..node_count {
            for right in left + 1..node_count {
                let mut vx = points[right].0 - points[left].0;
                let mut vy = points[right].1 - points[left].1;
                let distance = (vx * vx + vy * vy).sqrt();
                let minimum = 116.;
                if distance >= minimum {
                    continue;
                }
                if distance < 1. {
                    vx = 1.;
                    vy = 0.;
                }
                let distance = distance.max(1.);
                let shift = (minimum - distance) / 2.;
                points[left].0 -= vx / distance * shift;
                points[left].1 -= vy / distance * shift;
                points[right].0 += vx / distance * shift;
                points[right].1 += vy / distance * shift;
            }
        }
    }

    let min_x = points
        .iter()
        .map(|point| point.0)
        .fold(f32::INFINITY, f32::min);
    let min_y = points
        .iter()
        .map(|point| point.1)
        .fold(f32::INFINITY, f32::min);
    points
        .into_iter()
        .map(|(x, y)| (x - min_x + 80., y - min_y + 80.))
        .collect()
}

fn clustered_layout(node_count: usize, edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    let communities = louvain_communities(node_count, edges);
    let mut components =
        vec![Vec::new(); communities.iter().copied().max().map_or(0, |max| max + 1)];
    let mut degree = vec![0; node_count];
    for &(left, right) in edges {
        degree[left] += 1;
        degree[right] += 1;
    }
    let mut unlinked = Vec::new();
    for (node, &community) in communities.iter().enumerate() {
        if degree[node] == 0 {
            unlinked.push(node);
        } else {
            components[community].push(node);
        }
    }
    if !unlinked.is_empty() {
        components.push(unlinked);
    }
    components.retain(|component| !component.is_empty());
    components.sort_by_key(|component| std::cmp::Reverse(component.len()));

    let mut layouts = components
        .into_iter()
        .map(|component| {
            let local_index = component
                .iter()
                .enumerate()
                .map(|(index, node)| (*node, index))
                .collect::<std::collections::HashMap<_, _>>();
            let local_edges = edges
                .iter()
                .filter_map(|(source, target)| {
                    Some((*local_index.get(source)?, *local_index.get(target)?))
                })
                .collect::<Vec<_>>();
            let points = weknora_component_layout(component.len(), &local_edges);
            let min_x = points
                .iter()
                .map(|point| point.0)
                .fold(f32::INFINITY, f32::min);
            let min_y = points
                .iter()
                .map(|point| point.1)
                .fold(f32::INFINITY, f32::min);
            let max_x = points
                .iter()
                .map(|point| point.0)
                .fold(f32::NEG_INFINITY, f32::max);
            let max_y = points
                .iter()
                .map(|point| point.1)
                .fold(f32::NEG_INFINITY, f32::max);
            let points = points
                .into_iter()
                .map(|(x, y)| (x - min_x, y - min_y))
                .collect::<Vec<_>>();
            (
                component,
                points,
                (max_x - min_x + 280.).max(280.),
                (max_y - min_y + 72.).max(72.),
            )
        })
        .collect::<Vec<_>>();

    let total_area = layouts.iter().map(|item| item.2 * item.3).sum::<f32>();
    let row_limit = (total_area.sqrt() * 1.35).max(900.);
    let mut x = 0.;
    let mut y = 0.;
    let mut row_height: f32 = 0.;
    let mut placements = Vec::with_capacity(layouts.len());
    for (_, _, width, height) in &layouts {
        if x > 0. && x + width > row_limit {
            x = 0.;
            y += row_height + 260.;
            row_height = 0.;
        }
        placements.push((x, y));
        x += width + 260.;
        row_height = row_height.max(*height);
    }

    let mut result = vec![(0., 0.); node_count];
    for ((component, points, _, _), (offset_x, offset_y)) in layouts.drain(..).zip(placements) {
        for (node, (local_x, local_y)) in component.into_iter().zip(points) {
            result[node] = (local_x + offset_x, local_y + offset_y);
        }
    }
    result
}

impl Page for WikiPageView {
    fn title(&self, _cx: &App) -> SharedString {
        getnotic_i18n::tr("Knowledge Graph").into()
    }

    fn toolbar(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
}

impl Render for WikiPageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.lb().clone();
        *self.label_visibility.borrow_mut() = graph_label_layout(self.graph_state.read(cx));
        let relation_count = self
            .graph_state
            .read(cx)
            .edges
            .iter()
            .filter(|edge| !edge.hidden)
            .count();
        let notes = self.visible_sources.len();
        let groups = self.groups.clone();
        let active_group = self.active_group;
        let ego_center = self.ego_center.clone();
        let ego_depth = self.ego_depth;
        let ego_active = ego_center.is_some();
        let show_unlinked = self.show_unlinked;
        let show_arrows = self.show_arrows;
        let show_audio = self.show_audio;
        let show_text = self.show_text;
        let detail_level = self.detail_level;
        let active_group_name =
            active_group.and_then(|index| self.groups.get(index).map(|group| group.title.clone()));
        let selected_id = self
            .graph_state
            .read(cx)
            .nodes
            .iter()
            .find(|node| node.selected)
            .map(|node| node.id.to_string());
        let selected =
            selected_id.and_then(|id| self.visible_sources.iter().find(|source| source.id == id));
        let audio = self
            .visible_sources
            .iter()
            .filter(|source| source.kind == "audio")
            .count();
        let text_notes = notes.saturating_sub(audio);
        let (audio_color, text_color) = if theme.dark {
            (0x52b788, 0x6ea8fe)
        } else {
            (0x29946b, 0x3978d4)
        };
        div()
            .size_full()
            .relative()
            .bg(theme.window)
            .when(self.visible_sources.is_empty(), |this| {
                this.child(crate::ui::empty_state(
                    crate::ui::Ico::Network,
                    if self.sources.is_empty() {
                        getnotic_i18n::tr("No notes to map")
                    } else {
                        getnotic_i18n::tr("No matching sources found")
                    },
                    if self.sources.is_empty() {
                        self.error.as_deref().map_or_else(
                            || getnotic_i18n::tr("Create audio or text notes to see them here."),
                            |error| error,
                        )
                    } else {
                        getnotic_i18n::tr("Try a different search or select another group.")
                    },
                    cx,
                ))
            })
            .when(!self.visible_sources.is_empty(), |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right(px(216.))
                        .child(self._graph.clone()),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .left(px(16.))
                    .w(px(300.))
                    .child(
                        div()
                            .p(px(3.))
                            .rounded(px(9.))
                            .bg(theme.window)
                            .shadow_lg()
                            .child(Input::new(&self.search).w_full()),
                    ),
            )
            .when_some(active_group_name, |this, group_name| {
                this.child(
                    h_flex()
                        .absolute()
                        .top(px(72.))
                        .left(px(16.))
                        .gap(px(8.))
                        .items_center()
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(theme.window)
                        .border_1()
                        .border_color(theme.separator)
                        .shadow_sm()
                        .child(
                            div()
                                .text_size(ty::CAPTION)
                                .text_color(theme.text)
                                .truncate()
                                .child(format!(
                                    "{}: {}",
                                    getnotic_i18n::tr("Viewing group"),
                                    group_name
                                )),
                        )
                        .child(
                            Button::new("wiki-exit-group")
                                .ghost()
                                .small()
                                .label(getnotic_i18n::tr("Back to overview"))
                                .on_click(cx.listener(|this, _, _, cx| this.set_group(None, cx))),
                        ),
                )
            })
            .child(
                v_flex()
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
                    .w(px(184.))
                    .gap(px(9.))
                    .p(px(12.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(theme.separator)
                    .bg(theme.window)
                    .shadow_lg()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(ty::SECONDARY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child(if ego_center.is_some() {
                                        getnotic_i18n::tr("Neighbors")
                                    } else {
                                        getnotic_i18n::tr("All notes")
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(ty::CAPTION)
                                    .text_color(theme.text_secondary)
                                    .child(notes.to_string()),
                            ),
                    )
                    .child(legend_row(
                        audio_color,
                        getnotic_i18n::tr("Audio notes"),
                        audio,
                        theme.text,
                    ))
                    .child(legend_row(
                        text_color,
                        getnotic_i18n::tr("Text notes"),
                        text_notes,
                        theme.text,
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap(px(4.))
                            .child(
                                Button::new("wiki-filter-audio")
                                    .ghost()
                                    .small()
                                    .label(if show_audio {
                                        getnotic_i18n::tr("Hide audio")
                                    } else {
                                        getnotic_i18n::tr("Show audio")
                                    })
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.toggle_kind("audio", cx)),
                                    ),
                            )
                            .child(
                                Button::new("wiki-filter-text")
                                    .ghost()
                                    .small()
                                    .label(if show_text {
                                        getnotic_i18n::tr("Hide text")
                                    } else {
                                        getnotic_i18n::tr("Show text")
                                    })
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.toggle_kind("text", cx)),
                                    ),
                            ),
                    )
                    .child(div().w_full().h(px(1.)).bg(theme.separator))
                    .child(
                        div()
                            .text_size(ty::CAPTION)
                            .text_color(theme.text_secondary)
                            .child(getnotic_i18n::format(
                                "{notes} notes · {relations} links",
                                &[
                                    ("notes", notes.to_string()),
                                    ("relations", relation_count.to_string()),
                                ],
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap(px(4.))
                            .child(
                                Button::new("wiki-toggle-unlinked")
                                    .ghost()
                                    .small()
                                    .label(if show_unlinked {
                                        getnotic_i18n::tr("Hide unlinked")
                                    } else {
                                        getnotic_i18n::tr("Show unlinked")
                                    })
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.toggle_unlinked(cx)),
                                    ),
                            )
                            .child(
                                Button::new("wiki-toggle-arrows")
                                    .ghost()
                                    .small()
                                    .label(if show_arrows {
                                        getnotic_i18n::tr("Hide arrows")
                                    } else {
                                        getnotic_i18n::tr("Show arrows")
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_arrows(cx))),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(ty::CAPTION)
                                    .text_color(theme.text_secondary)
                                    .child(getnotic_i18n::tr("Graph detail")),
                            )
                            .children((0..=3).map(|level| {
                                let selected = detail_level == level;
                                Button::new(format!("wiki-detail-{level}"))
                                    .ghost()
                                    .small()
                                    .label(graph_detail_label(level))
                                    .when(selected, |button| button.text_color(theme.accent_text))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_detail_level(level, cx)
                                    }))
                            })),
                    )
                    .child(
                        v_flex()
                            .gap(px(5.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(ty::SECONDARY)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text)
                                            .child(getnotic_i18n::tr("Graph groups")),
                                    )
                                    .child(
                                        div()
                                            .text_size(ty::CAPTION)
                                            .text_color(theme.text_secondary)
                                            .child(groups.len().to_string()),
                                    ),
                            )
                            .child(
                                Button::new("wiki-show-all-groups")
                                    .ghost()
                                    .small()
                                    .label(getnotic_i18n::tr("Show full graph"))
                                    .disabled(active_group.is_none())
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.set_group(None, cx)),
                                    ),
                            )
                            .child(
                                div().max_h(px(280.)).overflow_y_scrollbar().child(
                                    v_flex().gap(px(3.)).children(
                                        groups.into_iter().enumerate().map(|(index, group)| {
                                            let stats = getnotic_i18n::format(
                                                "{notes} notes · {relations} links",
                                                &[
                                                    ("notes", group.ids.len().to_string()),
                                                    ("relations", group.relations.to_string()),
                                                ],
                                            );
                                            let label = format!("{} · {stats}", group.title);
                                            let selected = active_group == Some(index);
                                            Button::new(format!("wiki-group-{index}"))
                                                .ghost()
                                                .small()
                                                .label(label)
                                                .when(selected, |button| {
                                                    button.text_color(theme.accent_text)
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_group(Some(index), cx)
                                                }))
                                        }),
                                    ),
                                ),
                            ),
                    ),
            )
            .when_some(selected, |this, source| {
                let source_id = source.id.clone();
                let is_center = ego_center.as_deref() == Some(source.id.as_str());
                let neighbor_titles =
                    graph_neighbor_titles(&self.graph_state.read(cx), &source.id, &self.sources);
                this.child(
                    v_flex()
                        .absolute()
                        .left(px(16.))
                        .bottom(px(16.))
                        .w(px(340.))
                        .max_h(px(280.))
                        .gap(px(7.))
                        .p(px(12.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(theme.separator)
                        .bg(theme.window)
                        .shadow_lg()
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(ty::SECONDARY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text)
                                        .truncate()
                                        .child(source.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ty::CAPTION)
                                        .text_color(theme.text_secondary)
                                        .child(getnotic_i18n::tr(if source.kind == "audio" {
                                            "Audio note"
                                        } else {
                                            "Text note"
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .max_h(px(150.))
                                .overflow_y_scrollbar()
                                .text_size(ty::CAPTION)
                                .text_color(theme.text_secondary)
                                .child(source.content.chars().take(1200).collect::<String>()),
                        )
                        .child(
                            h_flex()
                                .gap(px(5.))
                                .child(
                                    Button::new("wiki-expand-neighbors")
                                        .ghost()
                                        .small()
                                        .label(getnotic_i18n::tr("Expand neighbors"))
                                        .disabled(
                                            ego_active && is_center && ego_depth >= MAX_EGO_DEPTH,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if ego_active && is_center {
                                                this.expand_ego(cx);
                                            } else {
                                                this.set_ego(Some(source_id.clone()), cx);
                                            }
                                        })),
                                )
                                .when(ego_center.is_some(), |row| {
                                    row.child(
                                        Button::new("wiki-back-overview")
                                            .ghost()
                                            .small()
                                            .label(getnotic_i18n::tr("Back to overview"))
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.set_ego(None, cx)
                                                }),
                                            ),
                                    )
                                }),
                        )
                        .when(!neighbor_titles.is_empty(), |card| {
                            card.child(
                                div()
                                    .text_size(ty::CAPTION)
                                    .text_color(theme.text_secondary)
                                    .truncate()
                                    .child(format!(
                                        "{}: {}",
                                        getnotic_i18n::tr("Neighbors"),
                                        neighbor_titles.join(" · ")
                                    )),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}

fn graph_neighbor_titles(state: &FlowState, id: &str, sources: &[NoteSource]) -> Vec<String> {
    let titles = sources
        .iter()
        .map(|source| (source.id.as_str(), source.title.as_str()))
        .collect::<HashMap<_, _>>();
    state
        .edges
        .iter()
        .filter_map(|edge| {
            let neighbor = if edge.source.as_ref() == id {
                edge.target.as_ref()
            } else if edge.target.as_ref() == id {
                edge.source.as_ref()
            } else {
                return None;
            };
            titles.get(neighbor).map(|title| (*title).to_owned())
        })
        .take(4)
        .collect()
}

fn graph_label_layout(state: &FlowState) -> HashMap<String, ((f32, f32, f32, f32), bool)> {
    let visible = state
        .nodes
        .iter()
        .filter(|node| !node.hidden)
        .collect::<Vec<_>>();
    let degree = |id: &str| {
        state
            .edges
            .iter()
            .filter(|edge| {
                !edge.hidden && (edge.source.as_ref() == id || edge.target.as_ref() == id)
            })
            .count()
    };
    let mut ordered = visible.clone();
    ordered.sort_by(|left, right| {
        right
            .selected
            .cmp(&left.selected)
            .then_with(|| degree(right.id.as_ref()).cmp(&degree(left.id.as_ref())))
            .then_with(|| left.id.cmp(&right.id))
    });

    let mut labels: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut visible_labels = HashMap::new();
    let dense_graph = visible.len() > 18;
    for node in ordered {
        if dense_graph && !node.selected && degree(node.id.as_ref()) < 2 {
            continue;
        }
        let (x, y) = state.viewport.flow_to_screen(node.position);
        let diameter = node.measured_width.map_or(10., |width| width.as_f32());
        let width = 132.;
        let height = 24.;
        let label_on_left = node.id.bytes().fold(0u8, |sum, byte| sum ^ byte) % 2 == 0;
        let candidates = if label_on_left {
            [
                (x - width - 8., y - 5., true),
                (x + diameter + 8., y - 5., false),
            ]
        } else {
            [
                (x + diameter + 8., y - 5., false),
                (x - width - 8., y - 5., true),
            ]
        };
        let candidate = candidates.into_iter().find(|(left, top, _)| {
            let bounds = (*left, *top, *left + width, *top + height);
            let label_collision = labels.iter().any(|other| {
                bounds.0 < other.2 && bounds.2 > other.0 && bounds.1 < other.3 && bounds.3 > other.1
            });
            !label_collision
        });
        if let Some((left, top, placed_left)) = candidate {
            let bounds = (left, top, left + width, top + height);
            labels.push(bounds);
            visible_labels.insert(node.id.to_string(), (bounds, placed_left));
        } else if node.selected {
            let (left, top, placed_left) = candidates[0];
            visible_labels.insert(
                node.id.to_string(),
                ((left, top, left + width, top + height), placed_left),
            );
        }
    }
    visible_labels
}

fn focus_graph_node(id: &str, state: &mut FlowState) {
    for node in &mut state.nodes {
        node.selected = node.id.as_ref() == id;
    }
    for edge in &mut state.edges {
        edge.selected = edge.source.as_ref() == id || edge.target.as_ref() == id;
    }
}

fn focus_graph_hover(id: &str, hovered: bool, state: &mut FlowState) {
    if hovered {
        for edge in &mut state.edges {
            edge.selected = edge.source.as_ref() == id || edge.target.as_ref() == id;
        }
    } else if let Some(selected) = state.nodes.iter().find(|node| node.selected) {
        let selected_id = selected.id.clone();
        for edge in &mut state.edges {
            edge.selected = edge.source == selected_id || edge.target == selected_id;
        }
    } else {
        for edge in &mut state.edges {
            edge.selected = false;
        }
    }
}

fn legend_row(color: u32, label: &str, count: usize, text: gpui_kit::Hsla) -> impl IntoElement {
    h_flex()
        .items_center()
        .gap(px(8.))
        .child(div().size(px(8.)).flex_none().rounded_full().bg(rgb(color)))
        .child(
            div()
                .flex_1()
                .text_size(ty::CAPTION)
                .text_color(text)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(ty::CAPTION)
                .text_color(text)
                .child(count.to_string()),
        )
}

fn graph_detail_label(level: u8) -> &'static str {
    match level {
        0 => getnotic_i18n::tr("Overview"),
        1 => getnotic_i18n::tr("1 hop"),
        2 => getnotic_i18n::tr("2 hops"),
        _ => getnotic_i18n::tr("All"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FlowEdge, FlowNode, FlowState, NoteSource, clustered_layout, focus_graph_hover,
        focus_graph_node, graph_detail_visible, graph_display_relationships, graph_ego_visible,
        graph_groups, graph_label_layout, graph_layout, graph_overview_visible,
        graph_relationships, push_unique_text, title_mentioned, tree_layout,
    };

    #[test]
    fn merged_note_parts_skip_empty_and_exact_duplicates() {
        let mut parts = vec!["Meeting".to_string()];
        push_unique_text(&mut parts, "Summary".into());
        push_unique_text(&mut parts, "Summary\n".into());
        push_unique_text(&mut parts, "  ".into());
        assert_eq!(parts, ["Meeting", "Summary"]);
    }

    #[test]
    fn wiki_groups_dense_communities_and_collects_unlinked_notes() {
        let mut sources = (0..8)
            .map(|index| NoteSource {
                id: format!("note:{index}"),
                title: format!("Topic {index}"),
                content: String::new(),
                kind: "text",
                links: Vec::new(),
            })
            .collect::<Vec<_>>();
        for (left, right) in [(0, 1), (1, 2), (0, 2), (3, 4), (4, 5), (3, 5)] {
            let target = sources[right].id.clone();
            sources[left].links.push(target);
        }

        let groups = graph_groups(&sources);
        let group_for = |id: &str| groups.iter().find(|group| group.ids.contains(id));
        let first = group_for("note:0").unwrap();
        let second = group_for("note:3").unwrap();
        let unlinked = group_for("note:6").unwrap();
        assert_eq!(first.ids.len(), 3);
        assert_eq!(first.relations, 3);
        assert_eq!(second.ids.len(), 3);
        assert_eq!(second.relations, 3);
        assert_ne!(first.title, second.title);
        assert_eq!(unlinked.title, getnotic_i18n::tr("Unlinked notes"));
        assert_eq!(unlinked.ids.len(), 2);
        assert_eq!(unlinked.relations, 0);
    }

    #[test]
    fn knowledge_graph_fit_can_scale_below_the_default_minimum() {
        let mut sources = (0..19)
            .map(|index| NoteSource {
                id: format!("note:{index}"),
                title: format!("Note {index}"),
                content: String::new(),
                kind: "text",
                links: Vec::new(),
            })
            .collect::<Vec<_>>();
        for index in 1..sources.len() {
            let previous = sources[index - 1].id.clone();
            sources[index].links.push(previous);
        }
        let (nodes, edges) = graph_layout(&sources);
        let mut state = FlowState::new(nodes, edges);
        state.min_zoom = 0.1;
        state.fit_view(48., 1200., 800.);

        assert!(state.viewport.zoom < 0.8);
        for node in &state.nodes {
            let (x, y) = state.viewport.flow_to_screen(node.position);
            assert!((0.0..=1200.0).contains(&x));
            assert!((0.0..=800.0).contains(&y));
        }
    }

    #[test]
    fn overlapping_graph_labels_keep_selected_note_visible() {
        let mut selected = FlowNode::new("c", 20., 20.).label("Selected note");
        selected.selected = true;
        let state = FlowState::new(
            vec![
                FlowNode::new("a", 20., 20.).label("First note"),
                FlowNode::new("b", 20., 20.).label("Second note"),
                selected,
            ],
            Vec::new(),
        );

        let labels = graph_label_layout(&state);
        assert!(labels.len() < state.nodes.len());
        assert!(labels.contains_key("c"));
    }

    #[test]
    fn graph_label_collision_uses_the_same_side_as_rendering() {
        let state = FlowState::new(
            vec![
                FlowNode::new("a", 0., 0.).label("First note"),
                FlowNode::new("b", 170., 0.).label("Second note"),
            ],
            Vec::new(),
        );
        let labels = graph_label_layout(&state);
        let first = labels["a"].0;
        let second = labels["b"].0;
        assert!(
            first.2 <= second.0
                || second.2 <= first.0
                || first.3 <= second.1
                || second.3 <= first.1
        );
    }

    #[test]
    fn focusing_a_note_highlights_only_its_direct_relations() {
        let mut state = FlowState::new(
            vec![
                FlowNode::new("a", 0., 0.),
                FlowNode::new("b", 0., 0.),
                FlowNode::new("c", 0., 0.),
            ],
            vec![FlowEdge::new("ab", "a", "b"), FlowEdge::new("bc", "b", "c")],
        );

        focus_graph_node("a", &mut state);
        assert!(state.nodes[0].selected);
        assert!(!state.nodes[1].selected);
        assert!(state.edges[0].selected);
        assert!(!state.edges[1].selected);
    }

    #[test]
    fn hovering_a_note_highlights_its_edges_and_restores_selection() {
        let mut state = FlowState::new(
            vec![FlowNode::new("a", 0., 0.), FlowNode::new("b", 0., 0.)],
            vec![FlowEdge::new("ab", "a", "b")],
        );
        focus_graph_hover("a", true, &mut state);
        assert!(state.edges[0].selected);
        focus_graph_hover("a", false, &mut state);
        assert!(!state.edges[0].selected);
        state.nodes[1].selected = true;
        focus_graph_hover("a", false, &mut state);
        assert!(state.edges[0].selected);
    }

    #[test]
    fn graph_detail_levels_follow_community_roots_and_hide_shelves_until_all() {
        let mut sources = (0..5)
            .map(|index| NoteSource {
                id: format!("note:{index}"),
                title: format!("Note {index}"),
                content: String::new(),
                kind: "text",
                links: Vec::new(),
            })
            .collect::<Vec<_>>();
        let first = sources[0].id.clone();
        let second = sources[1].id.clone();
        sources[1].links.push(first);
        sources[2].links.push(second);
        let edges = graph_relationships(&sources);
        let overview = graph_detail_visible(&sources, &edges, 0, true);
        let one_hop = graph_detail_visible(&sources, &edges, 1, true);
        let all = graph_detail_visible(&sources, &edges, 3, true);
        assert!(overview.len() <= one_hop.len());
        assert!(one_hop.len() < all.len());
        assert!(!overview.contains("note:4"));
        assert!(all.contains("note:4"));
    }

    #[test]
    fn graph_connects_notes_mentioned_by_title() {
        let sources = vec![
            NoteSource {
                id: "text:one".into(),
                title: "Project Atlas".into(),
                content: "Decisions for the project.".into(),
                kind: "text",
                links: Vec::new(),
            },
            NoteSource {
                id: "audio:two".into(),
                title: "Planning".into(),
                content: "We discussed Project Atlas today.".into(),
                kind: "audio",
                links: Vec::new(),
            },
        ];
        let (nodes, edges) = graph_layout(&sources);
        assert_eq!(nodes.len(), 2);
        assert_eq!(edges.len(), 1);
        assert!(nodes.iter().all(|node| {
            node.measured_width.unwrap().as_f32() <= 16.
                && node.measured_height.unwrap().as_f32() <= 16.
        }));
        assert!(
            (edges[0].source.as_ref() == "text:one" && edges[0].target.as_ref() == "audio:two")
                || (edges[0].source.as_ref() == "audio:two"
                    && edges[0].target.as_ref() == "text:one")
        );
    }

    #[test]
    fn display_graph_caps_inferred_links_per_node() {
        let mut sources = vec![NoteSource {
            id: "note:target".into(),
            title: "Target topic".into(),
            content: String::new(),
            kind: "text",
            links: Vec::new(),
        }];
        sources.extend((1..=5).map(|index| NoteSource {
            id: format!("note:{index}"),
            title: format!("Source {index}"),
            content: "Target topic".into(),
            kind: "text",
            links: Vec::new(),
        }));
        let relationships = (1..=5).map(|index| (index, 0)).collect::<Vec<_>>();
        assert_eq!(
            graph_display_relationships(&sources, &relationships).len(),
            3
        );
    }

    #[test]
    fn ego_graph_expands_by_bfs_depth() {
        let sources = (0..4)
            .map(|index| NoteSource {
                id: format!("note:{index}"),
                title: format!("Note {index}"),
                content: String::new(),
                kind: "text",
                links: Vec::new(),
            })
            .collect::<Vec<_>>();
        let relationships = vec![(0, 1), (1, 2), (2, 3)];
        assert_eq!(
            graph_ego_visible(&sources, &relationships, "note:0", 1).len(),
            2
        );
        assert_eq!(
            graph_ego_visible(&sources, &relationships, "note:0", 2).len(),
            3
        );
    }

    #[test]
    fn overview_keeps_high_degree_nodes_first() {
        let sources = (0..4)
            .map(|index| NoteSource {
                id: format!("note:{index}"),
                title: format!("Note {index}"),
                content: String::new(),
                kind: "text",
                links: Vec::new(),
            })
            .collect::<Vec<_>>();
        let visible = graph_overview_visible(&sources, &[(0, 1), (0, 2), (0, 3)], &sources, 2);
        assert!(visible.contains("note:0"));
        assert_eq!(visible.len(), 2);
    }

    #[test]
    fn short_titles_do_not_create_substring_edges() {
        assert!(!title_mentioned("adjust the setting", "ju"));
        assert!(title_mentioned("open Project Atlas now", "Project Atlas"));
        assert!(!title_mentioned("Subproject Atlas", "Project Atlas"));
    }

    #[test]
    fn tree_layout_is_stable_and_separates_nodes() {
        let edges = [(0, 1), (1, 2)];
        let positions = tree_layout(4, &edges);
        assert_eq!(positions, tree_layout(4, &edges));
        for left in 0..positions.len() {
            for right in left + 1..positions.len() {
                assert_ne!(positions[left], positions[right]);
            }
        }
    }

    #[test]
    fn disconnected_note_groups_are_spatially_separated() {
        let positions = clustered_layout(4, &[(0, 1), (2, 3)]);
        let center = |a: usize, b: usize| {
            (
                (positions[a].0 + positions[b].0) / 2.,
                (positions[a].1 + positions[b].1) / 2.,
            )
        };
        let first = center(0, 1);
        let second = center(2, 3);
        assert!((first.0 - second.0).hypot(first.1 - second.1) > 300.);
        assert_eq!(clustered_layout(1, &[]), vec![(0., 0.)]);
    }
}
