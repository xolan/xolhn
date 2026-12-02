use std::ops::Range;
use std::sync::Arc;

use super::IdCallback;

use gpui::prelude::*;
use gpui::{
    AnyElement, FontStyle, FontWeight, HighlightStyle, InteractiveText, Role, SharedString,
    StyledText, Text, UnderlineStyle, div, px, relative, rems,
};
use gpui_kit::component::v_flex;
use xolhn_core::html::sanitize_url;

use crate::state::{PreparedBlock, PreparedParagraph, PreparedStyledRun, VisibleCommentRow};
use crate::theme_bridge::UiColors;

fn build_highlight_styles(
    styled_runs: &[PreparedStyledRun],
    colors: &UiColors,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut highlights = Vec::with_capacity(styled_runs.len());
    for run in styled_runs {
        let mut style = HighlightStyle::default();
        if run.style.bold {
            style.font_weight = Some(FontWeight::BOLD);
        }
        if run.style.italic {
            style.font_style = Some(FontStyle::Italic);
        }
        if run.style.code {
            style.background_color = Some(colors.code_bg);
        }
        if run.style.is_link {
            style.color = Some(colors.link);
            style.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(colors.link),
                wavy: false,
            });
        }
        highlights.push((run.range.clone(), style));
    }
    highlights
}

fn block_element_key(owner_id: u64, block_idx: usize) -> u64 {
    owner_id
        .wrapping_shl(16)
        .wrapping_add((block_idx as u64) & 0xffff)
}

fn render_prepared_paragraph(
    id_tag: &'static str,
    block_key: u64,
    para: &PreparedParagraph,
    is_quote: bool,
    colors: &UiColors,
    a11y_active: bool,
) -> AnyElement {
    let mut wrapper = if is_quote {
        div()
            .w_full()
            .border_l_2()
            .border_color(colors.subtle)
            .pl_2p5()
            .py_0p5()
            .text_color(colors.muted)
    } else {
        div().w_full()
    };

    if para.has_links() {
        let highlights = build_highlight_styles(&para.styled_runs, colors);
        let styled = StyledText::new(para.text.clone()).with_highlights(highlights);
        let link_urls = Arc::clone(&para.link_urls);
        let interactive = InteractiveText::new((id_tag, block_key), styled).on_click(
            para.link_ranges.to_vec(),
            move |range_ix, _window, cx| {
                if let Some(url) = link_urls.get(range_ix).and_then(|u| sanitize_url(u)) {
                    cx.open_url(&url);
                }
            },
        );
        wrapper = wrapper.child(interactive);
        return wrapper.into_any_element();
    }

    if para.has_styles() {
        let highlights = build_highlight_styles(&para.styled_runs, colors);
        let styled = StyledText::new(para.text.clone()).with_highlights(highlights);
        if a11y_active {
            return wrapper
                .id((id_tag, block_key))
                .role(Role::Label)
                .aria_label(para.text.clone())
                .child(styled)
                .into_any_element();
        }
        return wrapper.child(styled).into_any_element();
    }

    // Fast path for plain paragraphs with no links or inline styles: avoids StyledText,
    // InteractiveText, hitboxes, element-state maps, and per-paragraph mouse-move handlers
    // while keeping screen-reader label support when assistive tech is active.
    wrapper
        .child(Text::new((id_tag, block_key).into(), para.text.clone()))
        .into_any_element()
}

/// Renders precomputed Hacker News HTML [`PreparedBlock`] items into a styled GPUI element tree.
#[allow(clippy::too_many_arguments)]
pub fn render_prepared_blocks(
    id_tag: &'static str,
    owner_id: u64,
    blocks: &[PreparedBlock],
    colors: &UiColors,
    line_height_mult: f32,
    ui_font: Option<&SharedString>,
    mono_font: &SharedString,
    a11y_active: bool,
) -> AnyElement {
    let lh = relative(line_height_mult);

    let mut container = v_flex()
        .w_full()
        .gap_2()
        .text_color(colors.text)
        .text_size(rems(0.92))
        .line_height(lh);

    if let Some(ui_font) = ui_font {
        container = container.font_family(ui_font.clone());
    }

    for (idx, block) in blocks.iter().enumerate() {
        match block {
            PreparedBlock::Paragraph(para) => {
                container = container.child(render_prepared_paragraph(
                    id_tag,
                    block_element_key(owner_id, idx),
                    para,
                    false,
                    colors,
                    a11y_active,
                ));
            }
            PreparedBlock::Quote(para) => {
                container = container.child(render_prepared_paragraph(
                    id_tag,
                    block_element_key(owner_id, idx),
                    para,
                    true,
                    colors,
                    a11y_active,
                ));
            }
            PreparedBlock::CodeBlock(code_text) => {
                container = container.child(
                    div()
                        .w_full()
                        .bg(colors.code_bg)
                        .border_1()
                        .border_color(colors.border)
                        .rounded(px(6.))
                        .p_2()
                        .overflow_x_hidden()
                        .text_size(rems(0.84))
                        .child(
                            div()
                                .font_family(mono_font.clone())
                                .child(code_text.clone()),
                        ),
                );
            }
        }
    }

    container.into_any_element()
}

/// Renders a single flattened comment row with depth rail, collapsible header, OP badge, and body.
#[allow(clippy::too_many_arguments)]
pub fn render_comment_row(
    row: &VisibleCommentRow,
    colors: &UiColors,
    line_height_mult: f32,
    ui_font: Option<&SharedString>,
    mono_font: &SharedString,
    now_unix: i64,
    is_mobile: bool,
    a11y_active: bool,
    on_toggle: IdCallback,
) -> AnyElement {
    let comment_id = row.id;
    let rail_color = colors.rails[(row.depth.saturating_sub(1)) % 4];
    let indent_px =
        px(((row.depth.saturating_sub(1)).min(7) as f32) * if is_mobile { 10.0 } else { 14.0 });

    let mut header = div()
        .id(("comment-head", row.id))
        .role(Role::Button)
        .aria_label(row.toggle_aria_label.clone())
        .aria_expanded(!row.is_collapsed)
        .w_full()
        .flex()
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .py_0p5()
        .text_size(rems(0.82));

    if is_mobile {
        header = header.min_h(px(32.));
    }

    let author_el = match &row.author {
        Some(author) => div()
            .font_weight(FontWeight::BOLD)
            .text_color(colors.text)
            .child(author.clone()),
        None => div()
            .font_weight(FontWeight::BOLD)
            .text_color(colors.subtle)
            .child("[deleted]"),
    };
    header = header.child(author_el);

    if row.is_op {
        header = header.child(
            div()
                .px_1p5()
                .py_0p5()
                .rounded(px(3.))
                .bg(colors.accent_soft)
                .text_color(colors.accent)
                .font_weight(FontWeight::BOLD)
                .text_size(rems(0.72))
                .child("OP"),
        );
    }

    let time = row.relative_time(now_unix);
    if !time.is_empty() {
        header = header.child(div().text_color(colors.muted).child(format!("· {time}")));
    }

    header = header.child(
        div()
            .ml_auto()
            .font_family(mono_font.clone())
            .text_color(colors.subtle)
            .child(row.collapse_indicator.clone()),
    );

    header = header.on_click(move |_, window, cx| {
        on_toggle(comment_id, window, cx);
    });

    let mut card = v_flex()
        .w_full()
        .pl_2p5()
        .border_l_2()
        .border_color(rail_color)
        .gap_1()
        .child(header);

    if !row.is_collapsed && !row.blocks.is_empty() {
        card = card.child(render_prepared_blocks(
            "comment-blk",
            row.id,
            &row.blocks,
            colors,
            line_height_mult,
            ui_font,
            mono_font,
            a11y_active,
        ));
    }

    div()
        .id(("comment-row", row.id))
        .w_full()
        .pl(indent_px)
        .mt_1p5()
        .child(card)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use xolhn_core::html::TextSpan;
    use xolhn_core::theme::ThemeId;

    #[test]
    fn highlight_styles_track_utf8_ranges_and_links() {
        let colors = UiColors::from(ThemeId::XolhnDark);
        let spans = vec![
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

        let para = PreparedParagraph::from_spans(&spans).expect("paragraph");
        let highlights = build_highlight_styles(&para.styled_runs, &colors);
        assert_eq!(para.text.as_ref(), "Hello 🌍 bold-link and code()");
        assert_eq!(highlights.len(), 2);
        assert_eq!(para.link_ranges.len(), 1);
        assert_eq!(para.link_urls.as_ref(), &["https://news.ycombinator.com"]);

        let link_range = &para.link_ranges[0];
        assert_eq!(&para.text[link_range.clone()], "bold-link");
        assert_eq!(highlights[0].0, link_range.clone());
        assert_eq!(highlights[0].1.font_weight, Some(FontWeight::BOLD));
        assert_eq!(highlights[0].1.color, Some(colors.link));
        assert!(highlights[0].1.underline.is_some());

        let code_range = &highlights[1].0;
        assert_eq!(&para.text[code_range.clone()], "code()");
        assert_eq!(highlights[1].1.font_style, Some(FontStyle::Italic));
        assert_eq!(highlights[1].1.background_color, Some(colors.code_bg));
    }
}
