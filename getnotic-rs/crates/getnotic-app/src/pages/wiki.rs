//! A cross-reference graph built only from audio and text notes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_graph::{
    ColorBy, Edge, GraphData, LabelMode, NetworkGraph, NetworkGraphEvent, Node, Selection,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
    px, rgb,
};

use super::Page;
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, ty};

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
    sources: Arc<Vec<NoteSource>>,
    relationships: Arc<Vec<(usize, usize)>>,
    loading: bool,
    filter_task: Option<gpui_kit::Task<()>>,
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
    selected_id: Option<String>,
    loaded_revision: Option<u64>,
    error: Option<String>,
    graph: Entity<NetworkGraph>,
    _subscriptions: Vec<Subscription>,
}

impl WikiPageView {
    pub fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(getnotic_i18n::tr("Search Knowledge Graph"))
        });
        let sources = Arc::new(Vec::new());
        let groups = Vec::new();
        let graph = cx.new(|cx| {
            NetworkGraph::new(cx)
                .with_label_mode(LabelMode::Auto)
                .with_color_by(ColorBy::Category)
                .arrows(true)
                .edge_labels(false)
                .group_hulls(false)
                .sticky_drag(true)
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
                    && Some(data.revision) != this.loaded_revision
                {
                    this.refresh(cx);
                }
            }),
            cx.subscribe_in(
                &graph,
                window,
                |this, _, event: &NetworkGraphEvent, _, cx| {
                    match event {
                        NetworkGraphEvent::SelectionChanged(Selection::Node(node)) => {
                            this.selected_id = Some(node.id.to_string());
                        }
                        NetworkGraphEvent::SelectionChanged(Selection::None) => {
                            this.selected_id = None;
                        }
                        NetworkGraphEvent::NodeActivated(node) => {
                            this.set_ego(Some(node.id.to_string()), cx);
                        }
                        _ => {}
                    }
                    cx.notify();
                },
            ),
        ];
        let mut this = Self {
            data,
            search,
            visible_sources: Vec::new(),
            sources,
            relationships: Arc::new(Vec::new()),
            loading: false,
            filter_task: None,
            groups,
            active_group: None,
            ego_center: None,
            ego_depth: 1,
            show_unlinked: true,
            show_arrows: true,
            show_audio: true,
            show_text: true,
            detail_level: 3,
            selected_id: None,
            loaded_revision: None,
            error: None,
            graph,
            _subscriptions: subscriptions,
        };
        if this.data.read(cx).section == crate::state::Section::Wiki {
            this.refresh(cx);
        }
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.filter_task = None;
        let library = self.data.read(cx).library.clone();
        let revision = self.data.read(cx).revision;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let sources = load_sources(&library)?;
                    let relationships =
                        graph_display_relationships(&sources, &graph_relationships(&sources));
                    let groups = graph_groups(&sources, &relationships);
                    Ok::<_, anyhow::Error>((sources, relationships, groups))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                if this.data.read(cx).revision != revision {
                    this.refresh(cx);
                    return;
                }
                match result {
                    Ok((sources, relationships, groups)) => {
                        this.sources = Arc::new(sources);
                        this.relationships = Arc::new(relationships);
                        this.groups = groups;
                        this.active_group = None;
                        this.error = None;
                        this.loaded_revision = Some(revision);
                        let query = this.search.read(cx).value();
                        this.filter(&query, cx);
                    }
                    Err(error) => this.error = Some(format!("Could not load notes: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_group(&mut self, group: Option<usize>, cx: &mut Context<Self>) {
        self.active_group = group;
        self.ego_center = None;
        self.ego_depth = 1;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
    }

    fn set_ego(&mut self, center: Option<String>, cx: &mut Context<Self>) {
        self.ego_center = center;
        self.active_group = None;
        self.ego_depth = 1;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
    }

    fn expand_ego(&mut self, cx: &mut Context<Self>) {
        if self.ego_center.is_none() || self.ego_depth >= MAX_EGO_DEPTH {
            return;
        }
        self.ego_depth += 1;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
    }

    fn toggle_unlinked(&mut self, cx: &mut Context<Self>) {
        self.show_unlinked = !self.show_unlinked;
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
    }

    fn toggle_arrows(&mut self, cx: &mut Context<Self>) {
        self.show_arrows = !self.show_arrows;
        self.graph.update(cx, |graph, cx| {
            graph.set_arrows(self.show_arrows, cx);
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
    }

    fn set_detail_level(&mut self, level: u8, cx: &mut Context<Self>) {
        self.detail_level = level.min(3);
        let query = self.search.read(cx).value();
        self.filter(&query, cx);
    }

    fn filter(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_lowercase();
        let sources = self.sources.clone();
        let relationships = self.relationships.clone();
        let groups = self.groups.clone();
        let active_group = self.active_group;
        let ego_center = self.ego_center.clone();
        let ego_depth = self.ego_depth;
        let detail_level = self.detail_level;
        let show_unlinked = self.show_unlinked;
        let show_audio = self.show_audio;
        let show_text = self.show_text;
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            let (visible_sources, edges) = cx
                .background_spawn(async move {
                    let detailed =
                        graph_detail_visible(&sources, &relationships, detail_level, show_unlinked);
                    let ego_ids = ego_center.as_deref().map(|center| {
                        graph_ego_visible(&sources, &relationships, center, ego_depth)
                    });
                    let linked: HashSet<&str> = relationships
                        .iter()
                        .flat_map(|(left, right)| {
                            [sources[*left].id.as_str(), sources[*right].id.as_str()]
                        })
                        .collect();
                    let mut visible_sources: Vec<NoteSource> = sources
                        .iter()
                        .filter(|source| {
                            let in_group = active_group
                                .and_then(|index| groups.get(index))
                                .is_none_or(|group| group.ids.contains(&source.id));
                            let in_ego =
                                ego_ids.as_ref().is_none_or(|ids| ids.contains(&source.id));
                            let included = ego_center.is_some()
                                || show_unlinked
                                || linked.contains(source.id.as_str());
                            let in_detail = ego_center.is_some()
                                || !query.is_empty()
                                || detail_level >= 3
                                || detailed.contains(&source.id);
                            let in_kind = (source.kind == "audio" && show_audio)
                                || (source.kind == "text" && show_text);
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
                        && ego_center.is_none()
                        && detail_level < 3
                        && visible_sources.len() > OVERVIEW_NODE_LIMIT
                    {
                        let visible_ids = graph_overview_visible(
                            &sources,
                            &relationships,
                            &visible_sources,
                            OVERVIEW_NODE_LIMIT,
                        );
                        visible_sources.retain(|source| visible_ids.contains(&source.id));
                    }
                    let remap = visible_sources
                        .iter()
                        .enumerate()
                        .map(|(i, source)| (source.id.as_str(), i))
                        .collect::<HashMap<_, _>>();
                    let edges = relationships
                        .iter()
                        .filter_map(|&(left, right)| {
                            Some((
                                *remap.get(sources[left].id.as_str())?,
                                *remap.get(sources[right].id.as_str())?,
                            ))
                        })
                        .collect::<Vec<_>>();
                    (visible_sources, edges)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.visible_sources = visible_sources.clone();
                let graph_data = graph_data(&visible_sources, &edges, &this.groups);
                let show_arrows = this.show_arrows;
                this.graph.update(cx, |graph, cx| {
                    graph.set_data(graph_data, cx);
                    graph.set_arrows(show_arrows, cx);
                });
                cx.notify();
            });
        }));
    }
}

pub(super) fn load_sources(library: &getnotic_core::Library) -> anyhow::Result<Vec<NoteSource>> {
    let store = getnotic_document_core::store::Store::open()?;
    let mut sources = store
        .search_entries()?
        .into_iter()
        .map(|entry| NoteSource {
            id: format!("note:{}", entry.id),
            content: format!("{}\n\n{}", entry.title, entry.body),
            title: entry.title,
            kind: "text",
            links: entry
                .links
                .into_iter()
                .filter(|link| !link.target.is_empty())
                .map(|link| format!("note:{}", link.target))
                .collect(),
        })
        .collect::<Vec<_>>();
    for meeting in library.list_meetings()? {
        let mut parts = vec![meeting.title.clone()];
        if let Some(summary) = library.summary(&meeting)? {
            push_unique_text(&mut parts, summary);
        }
        if let Some(transcript) = library.official_transcript(&meeting)? {
            push_unique_text(&mut parts, transcript);
        }
        if let Some(transcript) = library.transcript(&meeting)? {
            if !transcript.segments.is_empty() {
                push_unique_text(&mut parts, transcript.markdown());
            }
        }
        push_unique_text(&mut parts, library.notes(&meeting)?);
        if parts.len() > 1 {
            sources.push(NoteSource {
                id: format!("audio:{}", meeting.id),
                title: meeting.title,
                content: parts.join("\n\n"),
                kind: "audio",
                links: Vec::new(),
            });
        }
    }
    Ok(sources)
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
    let by_id = sources
        .iter()
        .enumerate()
        .map(|(i, source)| (source.id.as_str(), i))
        .collect::<HashMap<_, _>>();
    for (source_ix, source) in sources.iter().enumerate() {
        for link in &source.links {
            if let Some(&target_ix) = by_id.get(link.as_str()) {
                if source_ix != target_ix
                    && unique_edges.insert((source_ix.min(target_ix), source_ix.max(target_ix)))
                {
                    relationships.push((source_ix, target_ix));
                }
            }
        }
        for target_ix in 0..sources.len() {
            if source_ix != target_ix
                && title_mentioned_normalized(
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

fn graph_groups(sources: &[NoteSource], relationships: &[(usize, usize)]) -> Vec<GraphGroup> {
    if sources.is_empty() {
        return Vec::new();
    }

    let communities = louvain_communities(sources.len(), &relationships);
    let mut members = vec![Vec::new(); communities.iter().copied().max().unwrap_or(0) + 1];
    let mut degrees = vec![0; sources.len()];
    for &(left, right) in relationships {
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

fn graph_data(
    sources: &[NoteSource],
    relationships: &[(usize, usize)],
    groups: &[GraphGroup],
) -> GraphData {
    let nodes = sources
        .iter()
        .map(|source| {
            let group = groups.iter().enumerate().find_map(|(index, group)| {
                (group.relations > 0 && group.ids.contains(&source.id))
                    .then(|| format!("group-{index}"))
            });
            let mut node = Node::new(&source.id, &source.title, source.kind)
                .property("source_type", source.kind);
            if let Some(group) = group {
                node = node.group(group);
            }
            node
        })
        .collect();
    let edges = relationships
        .iter()
        .map(|&(source, target)| Edge::new(&sources[source].id, &sources[target].id, "related"))
        .collect();
    GraphData::new(nodes, edges)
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
    let roots = graph_groups(sources, relationships)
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
            ((distance[index] <= level as usize && !is_unlinked) || (show_unlinked && is_unlinked))
                .then(|| source.id.clone())
        })
        .collect()
}

#[cfg(test)]
pub(super) fn title_mentioned(content: &str, title: &str) -> bool {
    title_mentioned_normalized(&content.to_lowercase(), &title.trim().to_lowercase())
}

fn title_mentioned_normalized(content: &str, title: &str) -> bool {
    let title = title.trim();
    let char_count = title.chars().count();
    if title.is_empty()
        || (title.is_ascii() && char_count < 4)
        || (!title.is_ascii() && char_count < 2)
    {
        return false;
    }
    let content_lower = content;
    let title_lower = title;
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
        let page = cx.entity();
        let relation_count = self.graph.read(cx).edge_count();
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
        let selected = self
            .selected_id
            .as_deref()
            .and_then(|id| self.visible_sources.iter().find(|source| source.id == id));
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
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::empty_state(
                            crate::ui::Ico::Network,
                            if self.loading {
                                getnotic_i18n::tr("Indexing your library…")
                            } else if self.sources.is_empty() {
                                getnotic_i18n::tr("No notes to map")
                            } else {
                                getnotic_i18n::tr("No matching sources found")
                            },
                            if self.sources.is_empty() {
                                self.error.as_deref().map_or_else(
                                    || {
                                        getnotic_i18n::tr(
                                            "Create audio or text notes to see them here.",
                                        )
                                    },
                                    |error| error,
                                )
                            } else {
                                getnotic_i18n::tr("Try a different search or select another group.")
                            },
                            cx,
                        )),
                )
            })
            .when(!self.visible_sources.is_empty(), |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right(px(216.))
                        .child(self.graph.clone()),
                )
            })
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .absolute()
                        .top(px(60.))
                        .left(px(16.))
                        .text_color(theme.attention_text)
                        .child(error),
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
                            .occlude()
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
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(ty::CAPTION)
                                    .text_color(theme.text_secondary)
                                    .child(getnotic_i18n::tr("Graph detail")),
                            )
                            .child(
                                Button::new("wiki-detail")
                                    .outline()
                                    .small()
                                    .label(graph_detail_label(detail_level))
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for level in 0..=3 {
                                            let page = page.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(graph_detail_label(level))
                                                    .checked(detail_level == level)
                                                    .on_click(move |_, _, cx| {
                                                        page.update(cx, |this, cx| {
                                                            this.set_detail_level(level, cx)
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }),
                            ),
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
                                                .selected(selected)
                                                .label(label)
                                                .when(selected, |button| {
                                                    button
                                                        .bg(theme.accent_wash)
                                                        .text_color(theme.accent_text)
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
                    graph_neighbor_titles(&self.relationships, &source.id, &self.sources);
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

fn graph_neighbor_titles(
    relationships: &[(usize, usize)],
    id: &str,
    sources: &[NoteSource],
) -> Vec<String> {
    let titles = sources
        .iter()
        .map(|source| (source.id.as_str(), source.title.as_str()))
        .collect::<HashMap<_, _>>();
    relationships
        .iter()
        .filter_map(|&(left, right)| {
            let neighbor = if sources[left].id == id {
                sources[right].id.as_str()
            } else if sources[right].id == id {
                sources[left].id.as_str()
            } else {
                return None;
            };
            titles.get(neighbor).map(|title| (*title).to_owned())
        })
        .take(4)
        .collect()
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
    use super::*;
    use gpui_kit::Focusable as _;

    #[gpui::test]
    fn search_keeps_focus_above_the_graph(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library =
            getnotic_core::Library::open(getnotic_core::LibraryPaths::new(root.path())).unwrap();
        let data = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::theme::LbTheme(crate::theme::Palette::light()));
            cx.new(|_| AppData::new(library, getnotic_core::Settings::default()))
        });
        let mut wiki = None;
        let window = cx.add_window(|window, cx| {
            let page = cx.new(|cx| {
                let mut page = WikiPageView::new(data.clone(), window, cx);
                let sources = vec![NoteSource {
                    id: "note:1".into(),
                    title: "Meeting notes".into(),
                    content: "项目会议".into(),
                    kind: "text",
                    links: Vec::new(),
                }];
                page.graph.update(cx, |graph, cx| {
                    graph.set_data(graph_data(&sources, &[], &[]), cx)
                });
                page.sources = Arc::new(sources.clone());
                page.visible_sources = sources;
                page
            });
            wiki = Some(page.clone());
            gpui_kit::component::Root::new(page, window, cx)
        });
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        let wiki = wiki.unwrap();
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.simulate_click(gpui_kit::point(px(90.), px(32.)), Default::default());
        view.update(|window, cx| {
            assert!(
                wiki.read(cx)
                    .search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.simulate_input("会议");
        view.background_executor
            .advance_clock(std::time::Duration::from_millis(120));
        view.run_until_parked();
        view.update(|window, cx| {
            assert_eq!(wiki.read(cx).search.read(cx).value().as_ref(), "会议");
            assert_eq!(wiki.read(cx).graph.read(cx).node_count(), 1);
            window.draw(cx).clear(cx);
        });
        view.simulate_input("无匹配");
        view.background_executor
            .advance_clock(std::time::Duration::from_millis(120));
        view.run_until_parked();
        view.update(|_, cx| assert_eq!(wiki.read(cx).graph.read(cx).node_count(), 0));
    }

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

        let groups = graph_groups(&sources, &graph_relationships(&sources));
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
    fn graph_data_maps_note_types_groups_and_relationships() {
        let sources = vec![
            NoteSource {
                id: "audio:one".into(),
                title: "Planning".into(),
                content: String::new(),
                kind: "audio",
                links: Vec::new(),
            },
            NoteSource {
                id: "text:two".into(),
                title: "Project Atlas".into(),
                content: String::new(),
                kind: "text",
                links: Vec::new(),
            },
        ];
        let groups = vec![GraphGroup {
            title: "Planning".into(),
            ids: ["audio:one".into(), "text:two".into()].into(),
            relations: 1,
        }];

        let graph = graph_data(&sources, &[(0, 1)], &groups);

        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.nodes[0].category.as_ref(), "audio");
        assert_eq!(graph.nodes[0].group.as_deref(), Some("group-0"));
        assert_eq!(graph.nodes[1].properties[0].0.as_ref(), "source_type");
        assert_eq!(graph.nodes[1].properties[0].1.as_ref(), "text");
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(graph.edges[0].source.as_ref(), "audio:one");
        assert_eq!(graph.edges[0].target.as_ref(), "text:two");
    }

    #[test]
    fn graph_detail_levels_respect_unlinked_toggle() {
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
        let overview = graph_detail_visible(&sources, &edges, 0, false);
        let one_hop = graph_detail_visible(&sources, &edges, 1, false);
        assert!(graph_detail_visible(&sources, &edges, 0, true).contains("note:4"));
        let all = graph_detail_visible(&sources, &edges, 3, true);
        assert!(overview.len() <= one_hop.len());
        assert!(one_hop.len() < all.len());
        assert!(!overview.contains("note:4"));
        assert!(all.contains("note:4"));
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
}
