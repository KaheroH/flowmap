//! Scrolling with a margin: the cursor keeps `SCROLL_PADDING` rows visible above and below it,
//! like vim's `scrolloff`, until it nears either end of the list. Shared by every TUI that uses
//! flowmap so lists scroll the same way everywhere.

/// Rows kept visible on each side of the cursor.
pub const SCROLL_PADDING: usize = 10;

/// The first visible row after moving the cursor, given the previous first row.
///
/// The view only scrolls when the cursor comes within `SCROLL_PADDING` rows of an edge. A
/// viewport shorter than `2 * SCROLL_PADDING + 1` shrinks the margin, so the cursor stays as
/// close to the middle as it can.
pub fn offset(prev: usize, cursor: usize, len: usize, height: usize) -> usize {
    if height == 0 || len <= height {
        return 0;
    }
    let pad = SCROLL_PADDING.min(height.saturating_sub(1) / 2);
    let cursor = cursor.min(len - 1);
    let mut first = prev;
    if cursor < first + pad {
        first = cursor.saturating_sub(pad);
    }
    if cursor + pad >= first + height {
        first = cursor + pad + 1 - height;
    }
    first.min(len - height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_ten_rows_below_and_above() {
        // 100 rows, 30 visible: moving down scrolls once 10 rows remain below the cursor.
        assert_eq!(offset(0, 19, 100, 30), 0);
        assert_eq!(offset(0, 20, 100, 30), 1);
        assert_eq!(offset(1, 50, 100, 30), 31);
        // Moving back up doesn't scroll until 10 rows remain above.
        assert_eq!(offset(31, 41, 100, 30), 31);
        assert_eq!(offset(31, 40, 100, 30), 30);
        // The ends: no margin past the first or last row.
        assert_eq!(offset(30, 99, 100, 30), 70);
        assert_eq!(offset(70, 3, 100, 30), 0);
    }

    #[test]
    fn short_views_and_short_lists() {
        assert_eq!(offset(5, 7, 10, 30), 0, "everything fits");
        // 9 visible: the margin shrinks to 4, keeping the cursor centred.
        assert_eq!(offset(0, 5, 100, 9), 1);
        assert_eq!(offset(1, 50, 100, 9), 46);
        assert_eq!(offset(0, 0, 100, 0), 0);
    }
}
