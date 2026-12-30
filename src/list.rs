//! Long lists that only build the rows on screen.
use std::{hash::Hash, ops::Range};

use crate::{
    element::{Element, ElementId, div},
    shell::Cx,
};

/// Extra rows built above and below the viewport so fast scrolling never shows a gap.
const OVERSCAN: usize = 2;

/// What a scroll container looked like in the latest frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScrollInfo {
    pub offset: (f32, f32),
    pub viewport: (f32, f32),
    /// The viewport's width before layout rounded it to whole pixels: what its text wraps at.
    pub exact_width: f32,
    /// The furthest offsets the content allows (zero on an axis that does not overflow).
    pub max: (f32, f32),
    /// The container's top-left in the window.
    pub origin: (f32, f32),
}

impl Cx<'_> {
    /// The rows of a `count`-row list with `row_height` rows that are on screen (plus a few spare).
    /// Before the list has been laid out once, the window's height stands in for its viewport.
    /// A non-positive or non-finite row height returns an empty range.
    pub fn visible_rows(&self, id: impl Hash, count: usize, row_height: f32) -> Range<usize> {
        if !row_height.is_finite() || row_height <= 0. {
            return 0..0;
        }
        let info = self.scroll_info.get(&ElementId::new(id)).copied();
        let viewport_h = info.map_or(self.size().1, |i| i.viewport.1);
        let max_offset = (count as f32 * row_height - viewport_h).max(0.);
        let offset = info.map_or(0., |i| i.offset.1).clamp(0., max_offset);
        let first = (offset / row_height).floor() as usize;
        let last = ((offset + viewport_h) / row_height).ceil() as usize;
        first.saturating_sub(OVERSCAN).min(count)..last.saturating_add(OVERSCAN).min(count)
    }
}

/// A vertically scrolling list of `count` rows, each `row_height` tall. `row(i)` is called only for
/// the rows on screen, so a list of a million items costs no more than one of a hundred.
/// A non-positive or non-finite row height produces an empty list.
///
/// The returned element is the scroll container: size it with the usual methods (`h`, `grow`, ...).
///
/// ```ignore
/// uniform_list(cx, "files", self.files.len(), 24., |i| text(&self.files[i]))
///     .grow()
/// ```
pub fn uniform_list<S>(
    cx: &Cx,
    id: impl Hash,
    count: usize,
    row_height: f32,
    mut row: impl FnMut(usize) -> Element<S>,
) -> Element<S> {
    let id = ElementId::new(id);
    let range = cx.visible_rows(id, count, row_height);
    list_rows(id, count, row_height, range.clone(), range.map(|i| row(i)))
}

/// The scroll container of a `count`-row list whose visible rows (`range`, from
/// [`Cx::visible_rows`]) were built by the caller. Use it instead of [`uniform_list`] when building
/// the rows needs `cx` itself (for example to measure text).
/// A non-positive or non-finite row height produces an empty list.
pub fn list_rows<S>(
    id: impl Hash,
    count: usize,
    row_height: f32,
    range: Range<usize>,
    rows: impl IntoIterator<Item = Element<S>>,
) -> Element<S> {
    if !row_height.is_finite() || row_height <= 0. {
        return div().id(id).overflow_y_scroll();
    }
    let rows = rows.into_iter().map(|row| row.h(row_height));
    div().id(id).overflow_y_scroll().child(
        div()
            .h(count as f32 * row_height)
            .pt(range.start as f32 * row_height)
            .children(rows),
    )
}

#[cfg(test)]
mod tests {
    use crate::{Cx, Element, View, div, testing::TestHost};
    use std::ops::Range;

    struct Rows {
        height: f32,
        visible: Range<usize>,
    }

    impl View for Rows {
        fn view(&self, cx: &mut Cx) -> Element<Self> {
            let visible = cx.visible_rows("list", 10, self.height);
            assert_eq!(visible, self.visible);
            div().child(crate::uniform_list(cx, "list", 10, self.height, |_| div()).h(100.))
        }
    }

    #[test]
    fn invalid_row_heights_produce_an_empty_list_without_panicking() {
        for height in [0., -1., f32::NAN, f32::INFINITY] {
            TestHost::new(
                Rows {
                    height,
                    visible: 0..0,
                },
                (200., 100.),
            );
        }
    }

    #[test]
    fn extremely_small_row_heights_do_not_overflow_the_visible_range() {
        TestHost::new(
            Rows {
                height: f32::MIN_POSITIVE,
                visible: 0..10,
            },
            (200., 100.),
        );
    }
}
