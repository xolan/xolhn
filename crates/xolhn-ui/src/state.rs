use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::SharedString;
use xolhn_core::html::{ContentBlock, TextSpan, parse_hn_html, plain_text_excerpt};
use xolhn_core::model::{Comment, CommentSort, SearchHit, StoryThread, format_relative_time};
use xolhn_core::theme::ThemePalette;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppPaths {
    pub config_dir: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
}

pub type ChromeCallback = Arc<dyn Fn(ThemePalette) + Send + Sync>;

/// Logical-pixel safe area insets for screen edges obscured by system chrome or cutouts.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SafeAreaInsets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

impl SafeAreaInsets {
    /// Converts physical-pixel edge insets into logical pixels using `scale_factor`.
    pub fn from_physical_px(
        top: i32,
        bottom: i32,
        left: i32,
        right: i32,
        scale_factor: f32,
    ) -> Self {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        Self {
            top: (top.max(0) as f32) / scale,
            bottom: (bottom.max(0) as f32) / scale,
            left: (left.max(0) as f32) / scale,
            right: (right.max(0) as f32) / scale,
        }
    }

    /// Clamps non-finite or negative edge insets to `0.0`.
    pub fn sanitized(self) -> Self {
        let clamp = |value: f32| {
            if value.is_finite() {
                value.max(0.0)
            } else {
                0.0
            }
        };
        Self {
            top: clamp(self.top),
            bottom: clamp(self.bottom),
            left: clamp(self.left),
            right: clamp(self.right),
        }
    }

    /// Returns per-edge maximums after sanitizing both inset values.
    pub fn max_edges(self, other: Self) -> Self {
        let a = self.sanitized();
        let b = other.sanitized();
        Self {
            top: a.top.max(b.top),
            bottom: a.bottom.max(b.bottom),
            left: a.left.max(b.left),
            right: a.right.max(b.right),
        }
    }
}

/// Callback queried during rendering to retrieve platform safe-area insets for a scale factor.
pub type SafeAreaProvider = Arc<dyn Fn(f32) -> SafeAreaInsets + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LoadState<T> {
    #[default]
    Idle,
    Loading,
    Loaded(T),
    Error(String),
}

impl<T> LoadState<T> {
    pub const fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub const fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }

    pub const fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded(_))
    }

    pub const fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    pub const fn data(&self) -> Option<&T> {
        if let Self::Loaded(data) = self {
            Some(data)
        } else {
            None
        }
    }

    pub fn error(&self) -> Option<&str> {
        if let Self::Error(err) = self {
            Some(err.as_str())
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MobileTab {
    #[default]
    Feed,
    Search,
    Settings,
}

impl MobileTab {
    pub const ALL: [MobileTab; 3] = [Self::Feed, Self::Search, Self::Settings];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Feed => "Feed",
            Self::Search => "Search",
            Self::Settings => "Settings",
        }
    }
}

/// Theme-independent styling flags for a precomputed text run inside a comment or selftext paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PreparedSpanStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub is_link: bool,
}

impl PreparedSpanStyle {
    pub const fn is_plain(self) -> bool {
        !self.bold && !self.italic && !self.code && !self.is_link
    }
}

/// Byte range paired with precomputed inline style flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedStyledRun {
    pub range: Range<usize>,
    pub style: PreparedSpanStyle,
}

/// Precomputed paragraph/quote text ready for zero-concatenation rendering per frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedParagraph {
    pub text: SharedString,
    pub styled_runs: Arc<[PreparedStyledRun]>,
    pub link_ranges: Arc<[Range<usize>]>,
    pub link_urls: Arc<[String]>,
}

impl PreparedParagraph {
    /// Concatenates non-empty spans once and records UTF-8 highlight and link ranges.
    pub fn from_spans(spans: &[TextSpan]) -> Option<Self> {
        let mut full_text = String::new();
        let mut styled_runs = Vec::new();
        let mut link_ranges = Vec::new();
        let mut link_urls = Vec::new();

        for span in spans {
            if span.text.is_empty() {
                continue;
            }
            let start = full_text.len();
            full_text.push_str(&span.text);
            let end = full_text.len();

            if start < end && full_text.is_char_boundary(start) && full_text.is_char_boundary(end) {
                let is_link = span.link.is_some();
                if let Some(url) = &span.link {
                    link_ranges.push(start..end);
                    link_urls.push(url.clone());
                }

                let style = PreparedSpanStyle {
                    bold: span.bold,
                    italic: span.italic,
                    code: span.code,
                    is_link,
                };
                if !style.is_plain() {
                    styled_runs.push(PreparedStyledRun {
                        range: start..end,
                        style,
                    });
                }
            }
        }

        if full_text.is_empty() {
            return None;
        }

        Some(Self {
            text: SharedString::from(full_text),
            styled_runs: Arc::from(styled_runs),
            link_ranges: Arc::from(link_ranges),
            link_urls: Arc::from(link_urls),
        })
    }

    pub fn has_links(&self) -> bool {
        !self.link_ranges.is_empty()
    }

    pub fn has_styles(&self) -> bool {
        !self.styled_runs.is_empty()
    }
}

/// Render-ready HTML content block with precomputed `SharedString` text and inline span metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedBlock {
    Paragraph(PreparedParagraph),
    Quote(PreparedParagraph),
    CodeBlock(SharedString),
}

/// Converts parsed [`ContentBlock`] items into render-ready [`PreparedBlock`]s, filtering empty blocks.
pub fn prepare_content_blocks(blocks: &[ContentBlock]) -> Vec<PreparedBlock> {
    let mut prepared = Vec::with_capacity(blocks.len());
    for block in blocks {
        match block {
            ContentBlock::Paragraph(spans) => {
                if let Some(para) = PreparedParagraph::from_spans(spans) {
                    prepared.push(PreparedBlock::Paragraph(para));
                }
            }
            ContentBlock::Quote(spans) => {
                if let Some(para) = PreparedParagraph::from_spans(spans) {
                    prepared.push(PreparedBlock::Quote(para));
                }
            }
            ContentBlock::CodeBlock(code) => {
                prepared.push(PreparedBlock::CodeBlock(SharedString::from(code.clone())));
            }
        }
    }
    prepared
}

/// Parses HN HTML and converts it into shared render-ready [`PreparedBlock`] items.
pub fn parse_prepared_blocks(raw_html: &str) -> Arc<Vec<PreparedBlock>> {
    let blocks = parse_hn_html(raw_html);
    Arc::new(prepare_content_blocks(&blocks))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleCommentRow {
    pub id: u64,
    pub author: Option<SharedString>,
    pub blocks: Arc<Vec<PreparedBlock>>,
    pub created_at_i: i64,
    pub depth: usize,
    pub is_collapsed: bool,
    pub subtree_count: usize,
    pub is_op: bool,
    pub root_index: usize,
    pub has_children: bool,
    pub collapse_indicator: SharedString,
    pub toggle_aria_label: SharedString,
}

impl VisibleCommentRow {
    pub fn from_comment(
        comment: &Comment,
        story_author: &str,
        depth: usize,
        root_index: usize,
        is_collapsed: bool,
    ) -> Self {
        Self::from_prepared_comment(
            comment,
            story_author,
            depth,
            root_index,
            is_collapsed,
            comment.subtree_count(),
            parse_prepared_blocks(&comment.text_html),
        )
    }

    pub fn from_prepared_comment(
        comment: &Comment,
        story_author: &str,
        depth: usize,
        root_index: usize,
        is_collapsed: bool,
        subtree_count: usize,
        blocks: Arc<Vec<PreparedBlock>>,
    ) -> Self {
        let author = comment
            .author
            .as_deref()
            .filter(|a| !a.is_empty())
            .map(|a| SharedString::from(a.to_string()));
        let author_label = author.as_deref().unwrap_or("[deleted]");
        let collapse_indicator = if is_collapsed {
            SharedString::from(format!("[+{subtree_count}]"))
        } else {
            SharedString::new_static("[-]")
        };
        let toggle_aria_label = if is_collapsed {
            SharedString::from(format!("Expand comment by {author_label}"))
        } else {
            SharedString::from(format!("Collapse comment by {author_label}"))
        };

        Self {
            id: comment.id,
            author,
            blocks,
            created_at_i: comment.created_at_i,
            depth,
            is_collapsed,
            subtree_count,
            is_op: comment.is_op(story_author),
            root_index,
            has_children: !comment.children.is_empty(),
            collapse_indicator,
            toggle_aria_label,
        }
    }

    pub fn relative_time(&self, now_unix: i64) -> String {
        format_relative_time(self.created_at_i, now_unix)
    }
}

/// Parses optional story self-text HTML once into shared render-ready [`PreparedBlock`]s.
pub fn parse_selftext_blocks(text_html: Option<&str>) -> Arc<Vec<PreparedBlock>> {
    let raw = text_html.unwrap_or("").trim();
    if raw.is_empty() {
        Arc::new(Vec::new())
    } else {
        parse_prepared_blocks(raw)
    }
}

/// Thread payload together with pre-parsed HTML blocks, cached subtree counts, and initial flattened rows.
#[derive(Debug, Clone)]
pub struct PreparedThread {
    pub thread: StoryThread,
    pub selftext_blocks: Arc<Vec<PreparedBlock>>,
    pub comment_blocks: HashMap<u64, Arc<Vec<PreparedBlock>>>,
    pub subtree_counts: HashMap<u64, usize>,
    pub all_comment_ids: Arc<Vec<u64>>,
    pub loaded_comment_count: usize,
    pub visible_comments: Arc<Vec<VisibleCommentRow>>,
    pub sort_used: CommentSort,
    pub collapsed_used: HashSet<u64>,
}

impl PreparedThread {
    /// Pre-parses HTML, computes O(N) subtree sizes, and builds visible rows (intended for background threads).
    pub fn build(thread: StoryThread, sort: CommentSort, collapsed: &HashSet<u64>) -> Self {
        let selftext_blocks = parse_selftext_blocks(thread.story.text_html.as_deref());
        let mut comment_blocks = HashMap::new();
        let mut subtree_counts = HashMap::new();
        let mut all_comment_ids = Vec::new();
        let mut loaded_comment_count = 0usize;

        for root in &thread.comments {
            loaded_comment_count += prepare_comment_nodes(
                root,
                &mut comment_blocks,
                &mut subtree_counts,
                &mut all_comment_ids,
            );
        }

        let visible_comments = Arc::new(flatten_comments_prepared(
            &thread.comments,
            &thread.story.author,
            sort,
            collapsed,
            &comment_blocks,
            &subtree_counts,
        ));

        Self {
            thread,
            selftext_blocks,
            comment_blocks,
            subtree_counts,
            all_comment_ids: Arc::new(all_comment_ids),
            loaded_comment_count,
            visible_comments,
            sort_used: sort,
            collapsed_used: collapsed.clone(),
        }
    }
}

fn prepare_comment_nodes(
    comment: &Comment,
    comment_blocks: &mut HashMap<u64, Arc<Vec<PreparedBlock>>>,
    subtree_counts: &mut HashMap<u64, usize>,
    all_comment_ids: &mut Vec<u64>,
) -> usize {
    all_comment_ids.push(comment.id);
    comment_blocks.insert(comment.id, parse_prepared_blocks(&comment.text_html));

    let mut count = 1usize;
    for child in &comment.children {
        count += prepare_comment_nodes(child, comment_blocks, subtree_counts, all_comment_ids);
    }
    subtree_counts.insert(comment.id, count);
    count
}

/// Search hit paired with an optional precomputed plain-text excerpt for comment hits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSearchHit {
    pub hit: SearchHit,
    pub excerpt: Option<String>,
}

impl PreparedSearchHit {
    pub fn from_hit(hit: SearchHit) -> Self {
        let excerpt = match &hit {
            SearchHit::Comment(comment) => Some(plain_text_excerpt(&comment.text_html, 220)),
            SearchHit::Story(_) => None,
        };
        Self { hit, excerpt }
    }
}

pub fn flatten_comments(
    comments: &[Comment],
    story_author: &str,
    sort: CommentSort,
    collapsed: &HashSet<u64>,
) -> Vec<VisibleCommentRow> {
    let mut roots: Vec<&Comment> = comments.iter().collect();
    if sort == CommentSort::Newest {
        roots.sort_by_key(|lhs| std::cmp::Reverse(lhs.created_at_i));
    }

    let mut rows = Vec::new();
    for (root_index, root) in roots.into_iter().enumerate() {
        flatten_comment_node(root, story_author, 1, root_index, collapsed, &mut rows);
    }
    rows
}

fn flatten_comment_node(
    comment: &Comment,
    story_author: &str,
    depth: usize,
    root_index: usize,
    collapsed: &HashSet<u64>,
    out: &mut Vec<VisibleCommentRow>,
) {
    let is_collapsed = collapsed.contains(&comment.id);
    out.push(VisibleCommentRow::from_comment(
        comment,
        story_author,
        depth,
        root_index,
        is_collapsed,
    ));

    if !is_collapsed {
        for child in &comment.children {
            flatten_comment_node(child, story_author, depth + 1, root_index, collapsed, out);
        }
    }
}

/// Flattens comments using precomputed HTML blocks and subtree counts (zero HTML parsing on UI thread).
pub fn flatten_comments_prepared(
    comments: &[Comment],
    story_author: &str,
    sort: CommentSort,
    collapsed: &HashSet<u64>,
    comment_blocks: &HashMap<u64, Arc<Vec<PreparedBlock>>>,
    subtree_counts: &HashMap<u64, usize>,
) -> Vec<VisibleCommentRow> {
    let mut roots: Vec<&Comment> = comments.iter().collect();
    if sort == CommentSort::Newest {
        roots.sort_by_key(|lhs| std::cmp::Reverse(lhs.created_at_i));
    }

    let mut rows = Vec::with_capacity(comments.len());
    for (root_index, root) in roots.into_iter().enumerate() {
        flatten_comment_node_prepared(
            root,
            story_author,
            1,
            root_index,
            collapsed,
            comment_blocks,
            subtree_counts,
            &mut rows,
        );
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn flatten_comment_node_prepared(
    comment: &Comment,
    story_author: &str,
    depth: usize,
    root_index: usize,
    collapsed: &HashSet<u64>,
    comment_blocks: &HashMap<u64, Arc<Vec<PreparedBlock>>>,
    subtree_counts: &HashMap<u64, usize>,
    out: &mut Vec<VisibleCommentRow>,
) {
    let is_collapsed = collapsed.contains(&comment.id);
    let blocks = comment_blocks
        .get(&comment.id)
        .cloned()
        .unwrap_or_else(|| parse_prepared_blocks(&comment.text_html));
    let subtree_count = subtree_counts
        .get(&comment.id)
        .copied()
        .unwrap_or_else(|| comment.subtree_count());

    out.push(VisibleCommentRow::from_prepared_comment(
        comment,
        story_author,
        depth,
        root_index,
        is_collapsed,
        subtree_count,
        blocks,
    ));

    if !is_collapsed {
        for child in &comment.children {
            flatten_comment_node_prepared(
                child,
                story_author,
                depth + 1,
                root_index,
                collapsed,
                comment_blocks,
                subtree_counts,
                out,
            );
        }
    }
}

/// Computes `(old_range, new_count)` for `ListState::splice` when toggling collapse on `toggled_id`.
pub fn compute_comment_collapse_splice(
    old_rows: &[VisibleCommentRow],
    new_rows: &[VisibleCommentRow],
    toggled_id: u64,
    header_offset: usize,
) -> Option<(Range<usize>, usize)> {
    let old_pos = old_rows.iter().position(|r| r.id == toggled_id)?;
    let new_pos = new_rows.iter().position(|r| r.id == toggled_id)?;
    if old_pos != new_pos {
        return None;
    }

    let toggled_depth = old_rows[old_pos].depth;
    let old_end = old_rows[old_pos + 1..]
        .iter()
        .position(|r| r.depth <= toggled_depth)
        .map_or(old_rows.len(), |rel| old_pos + 1 + rel);
    let new_end = new_rows[new_pos + 1..]
        .iter()
        .position(|r| r.depth <= toggled_depth)
        .map_or(new_rows.len(), |rel| new_pos + 1 + rel);

    Some((
        (header_offset + old_pos)..(header_offset + old_end),
        new_end - new_pos,
    ))
}

pub fn collect_comment_ids(comments: &[Comment]) -> Vec<u64> {
    let mut ids = Vec::new();
    collect_comment_ids_into(comments, &mut ids);
    ids
}

fn collect_comment_ids_into(comments: &[Comment], out: &mut Vec<u64>) {
    for comment in comments {
        out.push(comment.id);
        collect_comment_ids_into(&comment.children, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_comment(
        id: u64,
        author: Option<&str>,
        created_at_i: i64,
        children: Vec<Comment>,
    ) -> Comment {
        Comment {
            id,
            parent_id: None,
            story_id: 100,
            author: author.map(str::to_string),
            text_html: format!("<p>comment {id}</p>"),
            created_at_i,
            children,
        }
    }

    #[test]
    fn empty_comments_produces_empty_rows_and_ids() {
        let rows = flatten_comments(&[], "alice", CommentSort::HnDefault, &HashSet::new());
        assert!(rows.is_empty());
        assert!(collect_comment_ids(&[]).is_empty());
    }

    #[test]
    fn nested_depth_tracking_and_root_index() {
        let tree = vec![
            make_comment(
                1,
                Some("alice"),
                1_000,
                vec![make_comment(
                    2,
                    Some("bob"),
                    1_010,
                    vec![make_comment(3, Some("carol"), 1_020, vec![])],
                )],
            ),
            make_comment(
                4,
                Some("dave"),
                1_030,
                vec![make_comment(5, Some("erin"), 1_040, vec![])],
            ),
        ];

        let rows = flatten_comments(&tree, "alice", CommentSort::HnDefault, &HashSet::new());
        let summary: Vec<(u64, usize, usize, usize, bool)> = rows
            .iter()
            .map(|r| (r.id, r.depth, r.root_index, r.subtree_count, r.has_children))
            .collect();

        assert_eq!(
            summary,
            vec![
                (1, 1, 0, 3, true),
                (2, 2, 0, 2, true),
                (3, 3, 0, 1, false),
                (4, 1, 1, 2, true),
                (5, 2, 1, 1, false),
            ]
        );
    }

    #[test]
    fn collapsing_node_hides_descendants_while_keeping_sibling_roots_visible() {
        let tree = vec![
            make_comment(
                10,
                Some("alice"),
                1_000,
                vec![make_comment(
                    11,
                    Some("bob"),
                    1_010,
                    vec![make_comment(12, Some("carol"), 1_020, vec![])],
                )],
            ),
            make_comment(
                20,
                Some("dave"),
                1_030,
                vec![make_comment(21, Some("erin"), 1_040, vec![])],
            ),
        ];

        let collapsed = HashSet::from([10]);
        let rows = flatten_comments(&tree, "alice", CommentSort::HnDefault, &collapsed);

        let ids: Vec<u64> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![10, 20, 21]);
        assert!(rows[0].is_collapsed);
        assert_eq!(rows[0].subtree_count, 3);
        assert!(rows[0].has_children);
        assert!(!rows[1].is_collapsed);
        assert_eq!(rows[1].root_index, 1);
    }

    #[test]
    fn newest_sort_reorders_top_level_roots_without_scrambling_children() {
        let tree = vec![
            make_comment(
                1,
                Some("alice"),
                1_000,
                vec![
                    make_comment(11, Some("bob"), 900, vec![]),
                    make_comment(12, Some("carol"), 1_500, vec![]),
                ],
            ),
            make_comment(
                2,
                Some("dave"),
                2_000,
                vec![
                    make_comment(21, Some("erin"), 2_500, vec![]),
                    make_comment(22, Some("frank"), 2_100, vec![]),
                ],
            ),
            make_comment(3, Some("grace"), 2_000, vec![]),
        ];

        let rows = flatten_comments(&tree, "alice", CommentSort::Newest, &HashSet::new());
        let ids_and_roots: Vec<(u64, usize)> = rows.iter().map(|r| (r.id, r.root_index)).collect();

        // Root 2 and Root 3 tie at 2_000 so original order (2 then 3) is preserved,
        // followed by Root 1 (1_000). Child order inside Root 2 (21, 22) and Root 1 (11, 12) is preserved.
        assert_eq!(
            ids_and_roots,
            vec![(2, 0), (21, 0), (22, 0), (3, 1), (1, 2), (11, 2), (12, 2),]
        );
    }

    #[test]
    fn is_op_matches_story_author() {
        let tree = vec![make_comment(
            1,
            Some("pg"),
            1_000,
            vec![
                make_comment(2, Some("other"), 1_010, vec![]),
                make_comment(3, None, 1_020, vec![]),
                make_comment(4, Some("pg"), 1_030, vec![]),
            ],
        )];

        let rows = flatten_comments(&tree, "pg", CommentSort::HnDefault, &HashSet::new());
        let op_flags: Vec<(u64, bool)> = rows.iter().map(|r| (r.id, r.is_op)).collect();
        assert_eq!(op_flags, vec![(1, true), (2, false), (3, false), (4, true)]);

        let empty_author_rows =
            flatten_comments(&tree, "", CommentSort::HnDefault, &HashSet::new());
        assert!(empty_author_rows.iter().all(|r| !r.is_op));
    }

    #[test]
    fn collect_comment_ids_returns_all_ids_recursively() {
        let tree = vec![
            make_comment(
                1,
                Some("a"),
                1_000,
                vec![
                    make_comment(
                        2,
                        Some("b"),
                        1_010,
                        vec![make_comment(3, Some("c"), 1_020, vec![])],
                    ),
                    make_comment(4, Some("d"), 1_030, vec![]),
                ],
            ),
            make_comment(5, Some("e"), 1_040, vec![]),
        ];

        assert_eq!(collect_comment_ids(&tree), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn load_state_helpers_work() {
        let idle: LoadState<u32> = LoadState::default();
        assert!(idle.is_idle());
        assert!(!idle.is_loading());
        assert_eq!(idle.data(), None);
        assert_eq!(idle.error(), None);

        let loading: LoadState<u32> = LoadState::Loading;
        assert!(loading.is_loading());

        let loaded = LoadState::Loaded(42);
        assert!(loaded.is_loaded());
        assert_eq!(loaded.data(), Some(&42));

        let err: LoadState<u32> = LoadState::Error("network timeout".to_string());
        assert!(err.is_error());
        assert_eq!(err.error(), Some("network timeout"));
    }

    #[test]
    fn prepared_thread_precomputes_blocks_counts_and_matches_flatten_comments() {
        use std::time::Instant;
        use xolhn_core::model::Story;

        // Build a synthetic 600-comment nested thread (60 roots x 10 nodes per subtree).
        let mut comments = Vec::new();
        let mut next_id = 1_000u64;
        for r in 0..60 {
            let root_id = next_id;
            next_id += 1;
            let mut sub_children = Vec::new();
            for _c in 0..9 {
                let cid = next_id;
                next_id += 1;
                sub_children.push(Comment {
                    id: cid,
                    parent_id: Some(root_id),
                    story_id: 1,
                    author: Some(if cid.is_multiple_of(5) { "pg" } else { "alice" }.to_string()),
                    text_html: format!(
                        "<p>Comment <b>{cid}</b> with <a href=\"https://example.com/{cid}\">link</a> &amp; <code>code()</code>.</p>"
                    ),
                    created_at_i: 1_700_000_000 + (cid as i64),
                    children: Vec::new(),
                });
            }
            // Add deeper nesting on first child so depth >= 3 exists.
            let nested = sub_children.split_off(7);
            if let Some(first_child) = sub_children.first_mut() {
                first_child.children = nested;
            }
            comments.push(Comment {
                id: root_id,
                parent_id: Some(1),
                story_id: 1,
                author: Some("pg".to_string()),
                text_html: format!(
                    "<p>Root thread {r} opening statement.</p><p>> Quoted point</p>"
                ),
                created_at_i: 1_700_000_000 + (r as i64) * 10,
                children: sub_children,
            });
        }

        let thread = StoryThread {
            story: Story {
                id: 1,
                title: "Ask HN: Benchmarks".to_string(),
                url: None,
                domain: None,
                author: "pg".to_string(),
                points: 300,
                num_comments: 600,
                created_at_i: 1_700_000_000,
                text_html: Some("<p>Body text</p>".to_string()),
                tags: vec!["ask_hn".to_string()],
            },
            comments,
            fetched_at: 1_700_001_000,
        };

        let start_build = Instant::now();
        let collapsed = HashSet::from([1_000u64]);
        let prepared = PreparedThread::build(thread.clone(), CommentSort::Newest, &collapsed);
        let build_elapsed = start_build.elapsed();

        assert_eq!(prepared.loaded_comment_count, 600);
        assert_eq!(prepared.all_comment_ids.len(), 600);
        assert_eq!(prepared.comment_blocks.len(), 600);
        assert_eq!(prepared.subtree_counts.len(), 600);
        assert_eq!(prepared.selftext_blocks.len(), 1);
        // Root 1_000 (with 9 descendants) is collapsed -> 591 visible rows.
        assert_eq!(prepared.visible_comments.len(), 591);

        let expected = flatten_comments(&thread.comments, "pg", CommentSort::Newest, &collapsed);
        assert_eq!(prepared.visible_comments.as_slice(), expected.as_slice());

        let start_reflat = Instant::now();
        let reflat = flatten_comments_prepared(
            &prepared.thread.comments,
            &prepared.thread.story.author,
            CommentSort::Newest,
            &HashSet::new(),
            &prepared.comment_blocks,
            &prepared.subtree_counts,
        );
        let reflat_elapsed = start_reflat.elapsed();
        assert_eq!(reflat.len(), 600);
        println!(
            "PreparedThread::build(600)={:?}, flatten_comments_prepared(600)={:?}",
            build_elapsed, reflat_elapsed
        );
    }

    #[test]
    fn compute_comment_collapse_splice_handles_collapse_expand_nested_and_leaf() {
        let tree = vec![
            make_comment(
                10,
                Some("alice"),
                1_000,
                vec![
                    make_comment(
                        11,
                        Some("bob"),
                        1_010,
                        vec![make_comment(12, Some("carol"), 1_020, vec![])],
                    ),
                    make_comment(13, Some("dave"), 1_025, vec![]),
                ],
            ),
            make_comment(20, Some("erin"), 1_030, vec![]),
        ];

        let expanded = flatten_comments(&tree, "alice", CommentSort::HnDefault, &HashSet::new());
        let collapsed_10 =
            flatten_comments(&tree, "alice", CommentSort::HnDefault, &HashSet::from([10]));
        // Collapsing root 10: rows 10,11,12,13 (indices 0..4 in comments, 1..5 in list) -> 1 row (10)
        assert_eq!(
            compute_comment_collapse_splice(&expanded, &collapsed_10, 10, 1),
            Some((1..5, 1))
        );
        // Expanding root 10 back: 1 row (index 1..2 in list) -> 4 rows
        assert_eq!(
            compute_comment_collapse_splice(&collapsed_10, &expanded, 10, 1),
            Some((1..2, 4))
        );

        // Collapsing nested comment 11 (rows at comment idx 1..3 -> list 2..4) -> 1 row
        let collapsed_11 =
            flatten_comments(&tree, "alice", CommentSort::HnDefault, &HashSet::from([11]));
        assert_eq!(
            compute_comment_collapse_splice(&expanded, &collapsed_11, 11, 1),
            Some((2..4, 1))
        );

        // Collapsing leaf comment 20 (comment idx 4 -> list 5..6) -> 1 row
        let collapsed_20 =
            flatten_comments(&tree, "alice", CommentSort::HnDefault, &HashSet::from([20]));
        assert_eq!(
            compute_comment_collapse_splice(&expanded, &collapsed_20, 20, 1),
            Some((5..6, 1))
        );

        // Missing ID returns None
        assert_eq!(
            compute_comment_collapse_splice(&expanded, &collapsed_10, 999, 1),
            None
        );
    }

    #[test]
    fn prepared_search_hit_precomputes_comment_excerpt() {
        use xolhn_core::model::{SearchCommentHit, Story};

        let story_hit = SearchHit::Story(Story {
            id: 1,
            title: "Hello".to_string(),
            url: None,
            domain: None,
            author: "alice".to_string(),
            points: 10,
            num_comments: 2,
            created_at_i: 1_700_000_000,
            text_html: None,
            tags: vec!["story".to_string()],
        });
        assert_eq!(PreparedSearchHit::from_hit(story_hit).excerpt, None);

        let comment_hit = SearchHit::Comment(SearchCommentHit {
            id: 2,
            story_id: 1,
            story_title: "Hello".to_string(),
            story_url: None,
            author: "bob".to_string(),
            text_html: "<p>Hello &amp; <i>world</i></p>".to_string(),
            created_at_i: 1_700_000_100,
        });
        let prepared = PreparedSearchHit::from_hit(comment_hit);
        assert_eq!(prepared.excerpt.as_deref(), Some("Hello & world"));
    }

    #[test]
    fn safe_area_from_physical_px_converts_and_guards_scale_and_negatives() {
        assert_eq!(
            SafeAreaInsets::from_physical_px(96, 72, -12, 48, 3.0),
            SafeAreaInsets {
                top: 32.0,
                bottom: 24.0,
                left: 0.0,
                right: 16.0,
            }
        );
        assert_eq!(
            SafeAreaInsets::from_physical_px(30, 15, 0, -5, 0.0),
            SafeAreaInsets {
                top: 30.0,
                bottom: 15.0,
                left: 0.0,
                right: 0.0,
            }
        );
        assert_eq!(
            SafeAreaInsets::from_physical_px(18, 24, 6, 12, f32::NAN),
            SafeAreaInsets {
                top: 18.0,
                bottom: 24.0,
                left: 6.0,
                right: 12.0,
            }
        );
    }

    #[test]
    fn safe_area_max_edges_sanitizes_and_picks_maximums() {
        let a = SafeAreaInsets {
            top: -5.0,
            bottom: 20.0,
            left: f32::NAN,
            right: 8.0,
        };
        let b = SafeAreaInsets {
            top: 40.0,
            bottom: f32::INFINITY,
            left: 12.0,
            right: 4.0,
        };
        assert_eq!(
            a.max_edges(b),
            SafeAreaInsets {
                top: 40.0,
                bottom: 20.0,
                left: 12.0,
                right: 8.0,
            }
        );
    }

    #[test]
    fn prepared_paragraph_precomputes_utf8_runs_links_and_plain_fast_path() {
        let plain_spans = vec![
            TextSpan {
                text: "Just plain text".to_string(),
                italic: false,
                bold: false,
                code: false,
                link: None,
            },
            TextSpan {
                text: String::new(),
                italic: true,
                bold: false,
                code: false,
                link: None,
            },
        ];
        let plain = PreparedParagraph::from_spans(&plain_spans).expect("non-empty paragraph");
        assert_eq!(plain.text.as_ref(), "Just plain text");
        assert!(!plain.has_styles());
        assert!(!plain.has_links());

        let rich_spans = vec![
            TextSpan {
                text: "Hello 🌍 ".to_string(),
                italic: false,
                bold: false,
                code: false,
                link: None,
            },
            TextSpan {
                text: "bold-link".to_string(),
                italic: false,
                bold: true,
                code: false,
                link: Some("https://news.ycombinator.com".to_string()),
            },
            TextSpan {
                text: " and ".to_string(),
                italic: false,
                bold: false,
                code: false,
                link: None,
            },
            TextSpan {
                text: "code()".to_string(),
                italic: true,
                bold: false,
                code: true,
                link: None,
            },
        ];
        let rich = PreparedParagraph::from_spans(&rich_spans).expect("rich paragraph");
        assert_eq!(rich.text.as_ref(), "Hello 🌍 bold-link and code()");
        assert!(rich.has_styles());
        assert!(rich.has_links());
        assert_eq!(rich.styled_runs.len(), 2);
        assert_eq!(rich.link_ranges.len(), 1);
        assert_eq!(rich.link_urls.as_ref(), &["https://news.ycombinator.com"]);
        assert_eq!(&rich.text[rich.link_ranges[0].clone()], "bold-link");
        assert_eq!(&rich.text[rich.styled_runs[1].range.clone()], "code()");

        // Empty-only spans produce None so empty blocks are filtered upfront.
        assert_eq!(
            PreparedParagraph::from_spans(&[TextSpan {
                text: String::new(),
                italic: false,
                bold: false,
                code: false,
                link: None,
            }]),
            None
        );
    }
}
