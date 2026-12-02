use std::sync::Arc;

use super::{ActionCallback, IdCallback, UrlCallback};

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ListAlignment,
    ListState, MouseButton, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, list, prelude::FluentBuilder as _,
    px, relative, rems, transparent_black,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use xolhn_core::model::{FeedKind, FeedPage, Story, current_unix_timestamp};

use crate::pull_to_refresh::{PullToRefreshState, PullToRefreshTarget, pull_to_refresh};
use crate::smooth_scroll::{SmoothScrollState, SmoothScrollTarget, smooth_scroll};
use crate::state::LoadState;
use crate::theme_bridge::UiColors;

const FEED_ITEM_HEIGHT_HINT_PX: f32 = 68.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedEmptyStatus {
    Loading,
    Error(String),
    Empty,
}

impl FeedEmptyStatus {
    pub fn from_load_state(state: &LoadState<FeedPage>) -> Self {
        match state {
            LoadState::Idle | LoadState::Loading => Self::Loading,
            LoadState::Error(msg) => Self::Error(msg.clone()),
            LoadState::Loaded(_) => Self::Empty,
        }
    }
}

#[derive(Clone)]
pub struct FeedCallbacks {
    pub on_select: IdCallback,
    pub on_open_url: UrlCallback,
    pub on_load_more: ActionCallback,
    pub on_refresh: ActionCallback,
}

/// Snapshot of display state pushed from `XolhnApp` into [`FeedPaneView`] whenever feed data,
/// selection, theme, settings, or viewport layout changes.
pub struct FeedPaneState {
    pub active_feed: FeedKind,
    pub empty_status: FeedEmptyStatus,
    pub stories: Arc<Vec<Story>>,
    pub selected_story_id: Option<u64>,
    pub has_more: bool,
    pub loading_more: bool,
    pub refreshing: bool,
    pub colors: UiColors,
    pub mono_font_override: Option<SharedString>,
    pub smooth_scrolling: bool,
    pub is_mobile: bool,
}

/// Isolated GPUI view entity for the virtualized story feed list.
///
/// Owning `ListState` inside its own entity ensures feed scrolling only re-renders the
/// feed pane while sibling cached panes (reader) replay from GPUI's view cache.
pub struct FeedPaneView {
    active_feed: FeedKind,
    empty_status: FeedEmptyStatus,
    stories: Arc<Vec<Story>>,
    selected_story_id: Option<u64>,
    has_more: bool,
    loading_more: bool,
    refreshing: bool,
    colors: UiColors,
    mono_font_override: Option<SharedString>,
    smooth_scrolling: bool,
    is_mobile: bool,
    callbacks: FeedCallbacks,
    list_state: ListState,
    smooth_scroll: SmoothScrollState,
    pull_to_refresh: PullToRefreshState,
}

impl FeedPaneView {
    pub fn new(
        callbacks: FeedCallbacks,
        colors: UiColors,
        mono_font_override: Option<SharedString>,
        smooth_scrolling: bool,
        is_mobile: bool,
    ) -> Self {
        Self {
            active_feed: FeedKind::Top,
            empty_status: FeedEmptyStatus::Loading,
            stories: Arc::new(Vec::new()),
            selected_story_id: None,
            has_more: false,
            loading_more: false,
            refreshing: false,
            colors,
            mono_font_override,
            smooth_scrolling,
            is_mobile,
            callbacks,
            list_state: ListState::new(0, ListAlignment::Top, px(0.)),
            smooth_scroll: SmoothScrollState::new(),
            pull_to_refresh: PullToRefreshState::new(),
        }
    }

    pub fn expected_item_count(&self) -> usize {
        if self.stories.is_empty() {
            0
        } else {
            self.stories.len() + 1
        }
    }

    /// Applies `next` and re-renders only if something the pane shows changed.
    pub fn sync_state(&mut self, next: FeedPaneState, cx: &mut Context<Self>) {
        // Exhaustive destructure: adding a field to `FeedPaneState` fails to compile here
        // until it is compared and stored.
        let FeedPaneState {
            active_feed,
            empty_status,
            stories,
            selected_story_id,
            has_more,
            loading_more,
            refreshing,
            colors,
            mono_font_override,
            smooth_scrolling,
            is_mobile,
        } = next;
        let unchanged = self.active_feed == active_feed
            && self.empty_status == empty_status
            && Arc::ptr_eq(&self.stories, &stories)
            && self.selected_story_id == selected_story_id
            && self.has_more == has_more
            && self.loading_more == loading_more
            && self.refreshing == refreshing
            && self.colors == colors
            && self.mono_font_override == mono_font_override
            && self.smooth_scrolling == smooth_scrolling
            && self.is_mobile == is_mobile;
        if unchanged {
            return;
        }
        self.active_feed = active_feed;
        self.empty_status = empty_status;
        self.stories = stories;
        self.selected_story_id = selected_story_id;
        self.has_more = has_more;
        self.loading_more = loading_more;
        self.refreshing = refreshing;
        self.colors = colors;
        self.mono_font_override = mono_font_override;
        self.smooth_scrolling = smooth_scrolling;
        self.is_mobile = is_mobile;
        cx.notify();
    }

    pub fn reset_empty(&self) {
        self.smooth_scroll.cancel();
        self.pull_to_refresh.reset();
        self.list_state.reset(0);
    }

    pub fn reset_list(&self) {
        self.list_state
            .reset_with_uniform_height(self.expected_item_count(), px(FEED_ITEM_HEIGHT_HINT_PX));
    }

    pub fn splice_appended(&self, prev_len: usize, new_len: usize) {
        if prev_len > 0 && new_len > prev_len {
            let added = new_len - prev_len;
            self.list_state.splice(prev_len..(prev_len + 1), added + 1);
        } else if prev_len > 0 {
            self.list_state.remeasure_items(prev_len..(prev_len + 1));
        } else {
            self.reset_list();
        }
    }

    pub fn remeasure_tail(&self) {
        if !self.stories.is_empty() {
            let tail = self.stories.len();
            self.list_state.remeasure_items(tail..(tail + 1));
        }
    }

    pub fn remeasure(&self) {
        self.list_state.remeasure();
    }

    pub fn cancel_smooth_scroll(&self) {
        self.smooth_scroll.cancel();
    }

    pub fn scroll_to_reveal_item(&self, idx: usize, cx: &mut Context<Self>) {
        self.smooth_scroll.cancel();
        self.list_state.scroll_to_reveal_item(idx);
        cx.notify();
    }
}

impl Render for FeedPaneView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expected = self.expected_item_count();
        if self.list_state.item_count() != expected {
            // Fallback only: the app should already have spliced or reset the list right after
            // syncing. Landing here resets the scroll position, so flag the missed update.
            log::warn!(
                "feed pane list count {} != expected {expected}; resetting list",
                self.list_state.item_count()
            );
            self.list_state
                .reset_with_uniform_height(expected, px(FEED_ITEM_HEIGHT_HINT_PX));
        }

        let ui_colors = self.colors;
        let is_mobile = self.is_mobile;

        if self.stories.is_empty() {
            let state_el = match &self.empty_status {
                FeedEmptyStatus::Loading => render_list_loading(
                    &format!("Loading {}…", self.active_feed.label()),
                    &ui_colors,
                ),
                FeedEmptyStatus::Error(msg) => {
                    render_list_error(msg, &ui_colors, self.callbacks.on_refresh.clone())
                }
                FeedEmptyStatus::Empty => render_list_empty(
                    "No stories found",
                    "Try refreshing or selecting another feed.",
                    &ui_colors,
                ),
            };

            let scroll_box = div()
                .id(if is_mobile {
                    "mobile-feed-scroll"
                } else {
                    "desktop-feed-scroll"
                })
                .size_full()
                .overflow_y_scroll()
                .child(state_el);

            let pull_empty = pull_to_refresh(
                if is_mobile {
                    "mobile-feed-empty-ptr"
                } else {
                    "desktop-feed-empty-ptr"
                },
                scroll_box,
                PullToRefreshTarget::AlwaysAtTop,
                &self.pull_to_refresh,
                self.refreshing,
                &ui_colors,
                self.callbacks.on_refresh.clone(),
            );

            return div()
                .relative()
                .size_full()
                .min_h_0()
                .overflow_hidden()
                .child(pull_empty)
                .into_any_element();
        }

        let stories = Arc::clone(&self.stories);
        let story_count = stories.len();
        let selected_id = self.selected_story_id;
        let mono_family = self
            .mono_font_override
            .clone()
            .unwrap_or_else(|| cx.theme().mono_font_family.clone());
        let has_more = self.has_more;
        let loading_more = self.loading_more;
        let now_unix = current_unix_timestamp();
        let on_select = self.callbacks.on_select.clone();
        let on_open_url = self.callbacks.on_open_url.clone();
        let on_load_more = self.callbacks.on_load_more.clone();

        let list_el = list(self.list_state.clone(), move |ix, _window, _cx| {
            if ix < story_count {
                let story = &stories[ix];
                let selected = selected_id == Some(story.id);
                if is_mobile {
                    render_mobile_story_card(
                        story,
                        selected,
                        &ui_colors,
                        now_unix,
                        &mono_family,
                        on_open_url.clone(),
                        on_select.clone(),
                    )
                } else {
                    render_desktop_story_row(
                        ix + 1,
                        story,
                        selected,
                        &ui_colors,
                        now_unix,
                        &mono_family,
                        on_select.clone(),
                        on_open_url.clone(),
                    )
                }
            } else if ix == story_count {
                render_feed_footer(has_more, loading_more, &ui_colors, on_load_more.clone())
            } else {
                div().into_any_element()
            }
        })
        .size_full();

        let smooth_list = smooth_scroll(
            list_el,
            SmoothScrollTarget::List(self.list_state.clone()),
            &self.smooth_scroll,
            self.smooth_scrolling,
        );

        let pull_list = pull_to_refresh(
            if is_mobile {
                "mobile-feed-ptr"
            } else {
                "desktop-feed-ptr"
            },
            smooth_list,
            PullToRefreshTarget::List(self.list_state.clone()),
            &self.pull_to_refresh,
            self.refreshing,
            &ui_colors,
            self.callbacks.on_refresh.clone(),
        );

        div()
            .id(if is_mobile {
                "mobile-feed-scroll"
            } else {
                "desktop-feed-scroll"
            })
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(pull_list)
            .vertical_scrollbar(&self.list_state)
            .into_any_element()
    }
}

/// Renders a desktop story row for the left/middle feed pane.
#[allow(clippy::too_many_arguments)]
pub fn render_desktop_story_row(
    rank: usize,
    story: &Story,
    selected: bool,
    colors: &UiColors,
    now_unix: i64,
    mono_font: &SharedString,
    on_select: IdCallback,
    on_open_url: UrlCallback,
) -> AnyElement {
    let story_id = story.id;
    let domain = story.display_domain();
    let target_url = story.effective_url();
    let has_external_url = story
        .url
        .as_deref()
        .is_some_and(|url| !url.trim().is_empty());
    let rel_time = story.relative_time(now_unix);
    let meta_text = format!("{domain} · {}p · {rel_time}", story.points);
    let comment_count = story.num_comments.to_string();
    let mono_family = mono_font.clone();

    let row_bg = if selected {
        colors.surface_2
    } else {
        transparent_black()
    };
    let left_border_color = if selected {
        colors.accent
    } else {
        transparent_black()
    };
    let hover_bg = colors.hover;

    div()
        .id(("desktop-story-row", story_id))
        .role(Role::Button)
        .aria_label(format!(
            "{rank}. {} ({domain}, {} comments)",
            story.title, story.num_comments
        ))
        .aria_selected(selected)
        .w_full()
        .border_b_1()
        .border_color(colors.border)
        .bg(row_bg)
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            on_select(story_id, window, cx);
        })
        .child(
            h_flex()
                .w_full()
                .px_2p5()
                .py_2()
                .gap_2()
                .items_start()
                .border_l_3()
                .border_color(left_border_color)
                .child(
                    div()
                        .w(px(18.))
                        .flex_shrink_0()
                        .pt(px(1.))
                        .font_family(mono_family.clone())
                        .text_size(rems(0.74))
                        .text_color(if selected {
                            colors.accent
                        } else {
                            colors.subtle
                        })
                        .font_weight(if selected {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .child(rank.to_string()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .line_clamp(2)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(rems(0.86))
                                .line_height(relative(1.3))
                                .text_color(colors.text)
                                .child(story.title.clone()),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(rems(0.74))
                                        .text_color(colors.subtle)
                                        .child(meta_text),
                                )
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.))
                                                .rounded_full()
                                                .bg(colors.accent_soft)
                                                .text_color(colors.accent)
                                                .font_family(mono_family)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(rems(0.70))
                                                .child(comment_count),
                                        )
                                        .when(has_external_url, |actions| {
                                            actions.child(
                                                div()
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation();
                                                    })
                                                    .child(
                                                        Button::new((
                                                            "desktop-story-url",
                                                            story_id,
                                                        ))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(IconName::ExternalLink)
                                                        .accessibility_label(format!(
                                                            "Open {domain} in browser"
                                                        ))
                                                        .tooltip("Open link in browser")
                                                        .on_click(move |_, window, cx| {
                                                            cx.stop_propagation();
                                                            on_open_url(
                                                                target_url.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        }),
                                                    ),
                                            )
                                        }),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

/// Renders a mobile story card where tapping the story opens comments by default and
/// a secondary button opens the external article URL.
pub fn render_mobile_story_card(
    story: &Story,
    selected: bool,
    colors: &UiColors,
    now_unix: i64,
    mono_font: &SharedString,
    on_open_url: UrlCallback,
    on_open_thread: IdCallback,
) -> AnyElement {
    let story_id = story.id;
    let target_url = story.effective_url();
    let has_external_url = story
        .url
        .as_deref()
        .is_some_and(|url| !url.trim().is_empty());
    let domain = story.display_domain();
    let rel_time = story.relative_time(now_unix);
    let points_and_time = format!("· {} pts · {rel_time}", story.points);
    let comment_count = story.num_comments.to_string();
    let mono_family = mono_font.clone();

    let card_bg = if selected {
        colors.surface_2
    } else {
        transparent_black()
    };
    let hover_bg = colors.hover;

    h_flex()
        .id(("mobile-story-card", story_id))
        .w_full()
        .items_center()
        .gap_2p5()
        .px_3()
        .py_2p5()
        .border_b_1()
        .border_color(colors.border)
        .bg(card_bg)
        .child(
            v_flex()
                .id(("mobile-story-thread", story_id))
                .role(Role::Button)
                .aria_label(format!(
                    "Open {} comments for {}",
                    story.num_comments, story.title
                ))
                .aria_selected(selected)
                .flex_1()
                .min_w_0()
                .gap_1()
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    on_open_thread(story_id, window, cx);
                })
                .child(
                    div()
                        .text_size(rems(0.92))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.32))
                        .text_color(colors.text)
                        .child(story.title.clone()),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .flex_wrap()
                        .text_size(rems(0.75))
                        .text_color(colors.muted)
                        .child(
                            div()
                                .px_1p5()
                                .py(px(1.))
                                .rounded(px(6.))
                                .bg(colors.accent_soft)
                                .text_color(colors.accent)
                                .font_family(mono_family)
                                .font_weight(FontWeight::BOLD)
                                .text_size(rems(0.72))
                                .child(format!("{comment_count} cmt")),
                        )
                        .child(
                            div()
                                .text_color(colors.subtle)
                                .font_weight(FontWeight::MEDIUM)
                                .child(domain.clone()),
                        )
                        .child(div().text_color(colors.muted).child(points_and_time)),
                ),
        )
        .when(has_external_url, |card| {
            card.child(
                div()
                    .id(("mobile-story-url", story_id))
                    .role(Role::Link)
                    .aria_label(format!("Open {domain} in browser"))
                    .flex_shrink_0()
                    .w(px(44.))
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).border_color(colors.accent))
                    .on_click(move |_, window, cx| {
                        on_open_url(target_url.clone(), window, cx);
                    })
                    .child(
                        Icon::new(IconName::ExternalLink)
                            .small()
                            .text_color(colors.link),
                    ),
            )
        })
        .into_any_element()
}

/// Renders the footer at the bottom of a story feed list (loading indicator, load-more button, or end-of-feed label).
pub fn render_feed_footer(
    has_more: bool,
    loading_more: bool,
    colors: &UiColors,
    on_load_more: ActionCallback,
) -> AnyElement {
    if loading_more {
        h_flex()
            .w_full()
            .items_center()
            .justify_center()
            .gap_2()
            .px_3()
            .py_3()
            .text_size(rems(0.80))
            .text_color(colors.muted)
            .child(
                Icon::new(IconName::LoaderCircle)
                    .small()
                    .text_color(colors.accent),
            )
            .child("Loading more...")
            .into_any_element()
    } else if has_more {
        div()
            .w_full()
            .px_3()
            .py_2p5()
            .child(
                Button::new("feed-load-more")
                    .secondary()
                    .small()
                    .w_full()
                    .label("Load more stories")
                    .on_click(move |_, window, cx| {
                        on_load_more(window, cx);
                    }),
            )
            .into_any_element()
    } else {
        h_flex()
            .w_full()
            .items_center()
            .justify_center()
            .px_3()
            .py_3()
            .text_size(rems(0.76))
            .text_color(colors.subtle)
            .child("End of feed")
            .into_any_element()
    }
}

/// Renders a centered loading placeholder for a story or search list.
pub fn render_list_loading(label: &str, colors: &UiColors) -> AnyElement {
    v_flex()
        .w_full()
        .items_center()
        .justify_center()
        .gap_2()
        .px_4()
        .py_8()
        .child(
            Icon::new(IconName::LoaderCircle)
                .large()
                .text_color(colors.accent),
        )
        .child(
            div()
                .text_size(rems(0.82))
                .text_color(colors.muted)
                .text_center()
                .child(label.to_string()),
        )
        .into_any_element()
}

/// Renders a centered empty-state message with title and subtitle.
pub fn render_list_empty(title: &str, subtitle: &str, colors: &UiColors) -> AnyElement {
    let mut container = v_flex()
        .w_full()
        .items_center()
        .justify_center()
        .gap_1p5()
        .px_4()
        .py_8()
        .child(Icon::new(IconName::Inbox).large().text_color(colors.subtle))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(rems(0.90))
                .text_color(colors.text)
                .text_center()
                .child(title.to_string()),
        );

    if !subtitle.is_empty() {
        container = container.child(
            div()
                .text_size(rems(0.78))
                .text_color(colors.muted)
                .text_center()
                .child(subtitle.to_string()),
        );
    }

    container.into_any_element()
}

/// Renders a centered error state with an alert icon, message, and retry button.
pub fn render_list_error(message: &str, colors: &UiColors, on_retry: ActionCallback) -> AnyElement {
    v_flex()
        .w_full()
        .items_center()
        .justify_center()
        .gap_2p5()
        .px_4()
        .py_8()
        .child(
            Icon::new(IconName::CircleAlert)
                .large()
                .text_color(colors.accent),
        )
        .child(
            div()
                .text_size(rems(0.82))
                .text_color(colors.text)
                .text_center()
                .child(message.to_string()),
        )
        .child(
            Button::new("story-list-retry")
                .secondary()
                .small()
                .icon(IconName::RefreshCw)
                .label("Retry")
                .on_click(move |_, window, cx| {
                    on_retry(window, cx);
                }),
        )
        .into_any_element()
}
