// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Rearranging the panels of one tab as they sit on screen: swapping with a
//! neighbour, joining or splitting a row, adding and removing. Each operation
//! takes the cursor slot (an index into the tab's panels, in screen order),
//! checks the limits before it changes anything, and returns where the
//! cursor goes so it follows the panel it moved. A plain swap leaves the
//! rows alone, so an automatic tab stays automatic; only a width change
//! turns it into an arranged one. Adding takes no cursor: a new panel goes to
//! the next free place.

use super::layout::{auto_rows, PanelId, Tab, MAX_ROWS, MAX_ROW_PANELS, MAX_TAB_PANELS};
use aekit::tui::ratatui::layout::{Position, Rect};

/// A row takes added panels up to this many while the tab has a free row left,
/// so three in a row is a choice and not where adding leads.
const EASY_ROW_PANELS: usize = 2;

/// The outer part of a panel, one in this many, that is not its middle.
const EDGE_SHARE: u16 = 4;

/// Why a retired word cannot be moved: it takes no place on the screen.
const NO_CELL: &str = "That word takes no place on the screen";

/// The cells of the tab as it is drawn: the size of each row and, for each
/// cell in screen order, the index of its panel. A retired word has no cell
/// wherever the list holds it, so it is left out and the rows match the grid.
fn cells(tab: &Tab) -> (Vec<u8>, Vec<usize>) {
    let cells: Vec<usize> = tab
        .panels
        .iter()
        .enumerate()
        .filter(|(_, p)| p.has_cell())
        .map(|(i, _)| i)
        .collect();
    let Some(rows) = &tab.rows else {
        return (auto_rows(cells.len()), cells);
    };
    let mut next = tab.panels.iter();
    let rows = rows
        .iter()
        .map(|n| {
            next.by_ref()
                .take(usize::from(*n))
                .filter(|p| p.has_cell())
                .count() as u8
        })
        .filter(|n| *n > 0)
        .collect();
    (rows, cells)
}

/// The panel indices of each row as the tab is drawn. A panel with no cell,
/// a retired word, is in no row.
pub fn grid(tab: &Tab) -> Vec<Vec<usize>> {
    let (rows, cells) = cells(tab);
    let mut next = cells.into_iter();
    rows.iter()
        .map(|n| next.by_ref().take(usize::from(*n)).collect())
        .collect()
}

/// The row and the column of cell `at`.
fn locate(rows: &[u8], at: usize) -> (usize, usize) {
    let mut start = 0;
    for (row, n) in rows.iter().enumerate() {
        let n = usize::from(*n);
        if at < start + n {
            return (row, at - start);
        }
        start += n;
    }
    (rows.len().saturating_sub(1), 0)
}

fn row_start(rows: &[u8], row: usize) -> usize {
    rows[..row].iter().map(|n| usize::from(*n)).sum()
}

/// The cell of panel `slot`, or why it has none.
fn cell_of(cells: &[usize], slot: usize) -> Result<usize, String> {
    cells
        .iter()
        .position(|i| *i == slot)
        .ok_or_else(|| NO_CELL.to_string())
}

/// Swaps the panel with its neighbour in the same row.
pub fn move_sideways(tab: &mut Tab, slot: usize, by: isize) -> Result<usize, String> {
    let (rows, cells) = cells(tab);
    let (row, col) = locate(&rows, cell_of(&cells, slot)?);
    let to = col
        .checked_add_signed(by)
        .filter(|c| *c < usize::from(rows[row]));
    let Some(to) = to else {
        return Err("The panel is at the edge of its row".to_string());
    };
    let target = cells[row_start(&rows, row) + to];
    tab.panels.swap(slot, target);
    Ok(target)
}

/// The panel above or below `slot`, in the same column or the last one of a
/// shorter row.
pub fn vertical_neighbour(tab: &Tab, slot: usize, by: isize) -> Result<usize, String> {
    let (rows, cells) = cells(tab);
    let (row, col) = locate(&rows, cell_of(&cells, slot)?);
    let Some(next) = row.checked_add_signed(by).filter(|r| *r < rows.len()) else {
        let edge = if by < 0 { "top" } else { "bottom" };
        return Err(format!("The panel is at the {edge} of the tab"));
    };
    Ok(cells[row_start(&rows, next) + col.min(usize::from(rows[next]) - 1)])
}

/// Swaps the panel with the one above or below it.
pub fn move_vertically(tab: &mut Tab, slot: usize, by: isize) -> Result<usize, String> {
    let target = vertical_neighbour(tab, slot, by)?;
    tab.panels.swap(slot, target);
    Ok(target)
}

/// Where a dragged panel lands on the panel under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// The two trade places.
    Swap,
    /// Beside the target, in its row.
    Left,
    Right,
    /// A row of its own over or under the row of the target.
    Above,
    Below,
}

impl Zone {
    /// The zone of `rect` at `at`: the outer quarter of each side puts the
    /// panel beside it, the outer quarter of the top and the bottom gives it a
    /// row, and the middle swaps.
    pub fn at(rect: Rect, at: Position) -> Zone {
        let edge = |size: u16| (size / EDGE_SHARE).max(1);
        let (x, y) = (at.x.saturating_sub(rect.x), at.y.saturating_sub(rect.y));
        if y < edge(rect.height) {
            Zone::Above
        } else if y >= rect.height.saturating_sub(edge(rect.height)) {
            Zone::Below
        } else if x < edge(rect.width) {
            Zone::Left
        } else if x >= rect.width.saturating_sub(edge(rect.width)) {
            Zone::Right
        } else {
            Zone::Swap
        }
    }

    /// The part of the target to light up, on the side the panel goes to.
    pub fn part_of(self, rect: Rect) -> Rect {
        let (w, h) = (
            (rect.width / EDGE_SHARE).max(1),
            (rect.height / EDGE_SHARE).max(1),
        );
        match self {
            Zone::Swap => rect,
            Zone::Left => Rect { width: w, ..rect },
            Zone::Right => Rect {
                x: rect.right().saturating_sub(w),
                width: w,
                ..rect
            },
            Zone::Above => Rect { height: h, ..rect },
            Zone::Below => Rect {
                y: rect.bottom().saturating_sub(h),
                height: h,
                ..rect
            },
        }
    }
}

/// Puts the panel at `from` where `zone` says on the panel at `to`. Every zone
/// but a swap turns an automatic tab into an arranged one.
pub fn drop_on(tab: &mut Tab, from: usize, to: usize, zone: Zone) -> Result<usize, String> {
    let (Some(moved), Some(target)) = (tab.panels.get(from), tab.panels.get(to)) else {
        return Ok(from);
    };
    let (moved, target) = (*moved, *target);
    if from == to {
        return Ok(from);
    }
    if zone == Zone::Swap {
        tab.panels.swap(from, to);
        return Ok(to);
    }
    if grid_count(tab) > MAX_TAB_PANELS {
        return Err(too_many());
    }
    let mut rows: Vec<Vec<PanelId>> = grid(tab)
        .into_iter()
        .map(|row| row.into_iter().map(|i| tab.panels[i]).collect())
        .collect();
    for row in &mut rows {
        row.retain(|p| *p != moved);
    }
    rows.retain(|row| !row.is_empty());
    let Some((row, col)) = rows
        .iter()
        .enumerate()
        .find_map(|(r, row)| Some((r, row.iter().position(|p| *p == target)?)))
    else {
        return Err(NO_CELL.to_string());
    };
    match zone {
        Zone::Swap => {}
        Zone::Left => rows[row].insert(col, moved),
        Zone::Right => rows[row].insert(col + 1, moved),
        Zone::Above => rows.insert(row, vec![moved]),
        Zone::Below => rows.insert(row + 1, vec![moved]),
    }
    if rows[row].len() > MAX_ROW_PANELS {
        return Err(format!("At most {MAX_ROW_PANELS} panels in a row"));
    }
    if rows.len() > MAX_ROWS {
        return Err(format!("At most {MAX_ROWS} rows"));
    }
    tab.rows = Some(rows.iter().map(|row| row.len() as u8).collect());
    tab.panels = rows.into_iter().flatten().collect();
    Ok(tab.panels.iter().position(|p| *p == moved).unwrap_or(0))
}

fn too_many() -> String {
    format!("Only a tab of at most {MAX_TAB_PANELS} panels can be arranged")
}

/// Takes the retired words off the tab, which draw nothing, unless that would
/// leave it empty. Returns where the panel at `slot` is afterwards.
fn drop_retired(tab: &mut Tab, mut slot: usize) -> usize {
    while let Some(at) = tab.panels.iter().position(|p| p.is_retired()) {
        if tab.panels.len() == 1 {
            break;
        }
        if let Some(rows) = &mut tab.rows {
            let (row, _) = locate(rows, at);
            rows[row] -= 1;
            if rows[row] == 0 {
                rows.remove(row);
            }
        }
        tab.panels.remove(at);
        if slot > at {
            slot -= 1;
        }
    }
    slot.min(tab.panels.len() - 1)
}

/// The panels of the tab that take a cell, which is every panel but a retired
/// word.
pub fn grid_count(tab: &Tab) -> usize {
    tab.panels.iter().filter(|p| p.has_cell()).count()
}

/// Splits the row of the panel in two, or joins a panel that has a row of its
/// own to the row below or above it when that has room. The split falls before
/// the panel, or after it when it is the first of the row.
pub fn toggle_width(tab: &mut Tab, slot: usize) -> Result<usize, String> {
    if grid_count(tab) > MAX_TAB_PANELS {
        return Err(too_many());
    }
    let mut work = tab.clone();
    let slot = drop_retired(&mut work, slot);
    if !work.panels[slot].has_cell() {
        return Err(NO_CELL.to_string());
    }
    let mut rows = match &work.rows {
        Some(rows) => rows.clone(),
        None => auto_rows(work.panels.len()),
    };
    let (row, col) = locate(&rows, slot);
    let roomy = |n: &u8| usize::from(*n) < MAX_ROW_PANELS;
    if rows[row] > 1 {
        if rows.len() >= MAX_ROWS {
            return Err(format!("At most {MAX_ROWS} rows"));
        }
        let first = col.max(1) as u8;
        let rest = rows[row] - first;
        rows[row] = first;
        rows.insert(row + 1, rest);
    } else if rows.get(row + 1).is_some_and(roomy) {
        rows[row + 1] += 1;
        rows.remove(row);
    } else if row > 0 && roomy(&rows[row - 1]) {
        rows[row - 1] += 1;
        rows.remove(row);
    } else {
        return Err("No row beside it has room for one more panel".to_string());
    }
    work.rows = Some(rows);
    *tab = work;
    Ok(slot)
}

/// The rows of two panels, which are the ones that can be split in thirds.
pub fn pairs(tab: &Tab) -> Vec<[PanelId; 2]> {
    if tab.rows.is_none() {
        return Vec::new();
    }
    grid(tab)
        .iter()
        .filter_map(|row| match row.as_slice() {
            [a, b] => Some([tab.panels[*a], tab.panels[*b]]),
            _ => None,
        })
        .collect()
}

/// Fits the widths to the rows after a change: a panel keeps its two columns
/// only beside one other panel, and a wide table that got a narrow neighbour,
/// which `before` does not have, takes two.
pub fn settle_widths(tab: &mut Tab, before: &[[PanelId; 2]]) {
    let mut wide = Vec::new();
    for pair in pairs(tab) {
        let had = before.iter().any(|b| pair.iter().all(|p| b.contains(p)));
        let marked = pair.iter().any(|p| tab.wide.contains(p));
        let two = |p: &PanelId| {
            if had || marked {
                tab.wide.contains(p)
            } else {
                p.is_wide()
            }
        };
        let chosen: Vec<PanelId> = pair.iter().copied().filter(two).collect();
        if let [one] = chosen.as_slice() {
            wide.push(*one);
        }
    }
    tab.wide = wide;
}

/// Gives the panel the next width beside its neighbour: half of the row, two
/// thirds, one third.
pub fn cycle_width(tab: &mut Tab, slot: usize) -> Result<usize, String> {
    if grid_count(tab) > MAX_TAB_PANELS {
        return Err(too_many());
    }
    let mut work = tab.clone();
    let slot = drop_retired(&mut work, slot);
    let panel = work.panels[slot];
    if work.rows.is_none() {
        work.rows = Some(auto_rows(work.panels.len()));
    }
    let Some(pair) = pairs(&work).into_iter().find(|p| p.contains(&panel)) else {
        return Err("Only a row of two panels can change its widths".to_string());
    };
    let other = if pair[0] == panel { pair[1] } else { pair[0] };
    let next = match (work.wide.contains(&panel), work.wide.contains(&other)) {
        (true, _) => Some(other),
        (_, true) => None,
        _ => Some(panel),
    };
    work.wide.retain(|p| !pair.contains(p));
    work.wide.extend(next);
    *tab = work;
    Ok(slot)
}

/// Where the next panel lands in the rows of an arranged tab: the end of the
/// last row when it has room, a new row when the tab has a free one, otherwise
/// the end of the first row with room. Returns the index among the grid
/// panels and the row it joins, `None` when it opens a new row.
fn free_place(rows: &[u8]) -> (usize, Option<usize>) {
    let total: usize = rows.iter().map(|n| usize::from(*n)).sum();
    let easy = |n: &u8| usize::from(*n) < EASY_ROW_PANELS;
    let roomy = |n: &u8| usize::from(*n) < MAX_ROW_PANELS;
    match rows.last() {
        Some(last) if easy(last) => (total, Some(rows.len() - 1)),
        _ if rows.len() < MAX_ROWS => (total, None),
        _ => {
            let row = rows
                .iter()
                .position(easy)
                .or_else(|| rows.iter().position(roomy))
                .unwrap_or(rows.len() - 1);
            (row_start(rows, row) + usize::from(rows[row]), Some(row))
        }
    }
}

/// The index `add` puts a new grid panel at: the end of an automatic tab, the
/// next free place of an arranged one.
pub fn insert_point(tab: &Tab) -> usize {
    let mut work = tab.clone();
    drop_retired(&mut work, 0);
    match &work.rows {
        None => work.panels.len(),
        Some(rows) => free_place(rows).0,
    }
}

/// Adds `panel` in the next free place, so one action fills the tab. It goes at
/// the end of an automatic tab, whose grid then reflows, and in an arranged tab
/// at the end of the last row with room, or on a row of its own. A tab holds at
/// most `MAX_TAB_PANELS` panels.
pub fn add(tab: &mut Tab, panel: PanelId) -> Result<usize, String> {
    if tab.panels.contains(&panel) {
        return Err(format!("{} is already on the tab", panel.label()));
    }
    if grid_count(tab) >= MAX_TAB_PANELS {
        return Err(format!("A tab holds at most {MAX_TAB_PANELS} panels"));
    }
    drop_retired(tab, 0);
    let at = insert_point(tab);
    if let Some(rows) = &mut tab.rows {
        match free_place(rows).1 {
            Some(row) => rows[row] += 1,
            None => rows.push(1),
        }
    }
    tab.panels.insert(at, panel);
    Ok(at)
}

/// Takes the panel off the tab. A tab keeps at least one panel.
pub fn remove(tab: &mut Tab, slot: usize) -> Result<usize, String> {
    if tab.panels.len() == 1 {
        return Err("A tab needs at least one panel".to_string());
    }
    if let Some(mut rows) = tab.rows.take() {
        let (row, _) = locate(&rows, slot);
        rows[row] -= 1;
        if rows[row] == 0 {
            rows.remove(row);
        }
        tab.rows = Some(rows);
    }
    tab.panels.remove(slot);
    Ok(slot.min(tab.panels.len() - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::layout::Layout;

    fn tab(text: &str) -> Tab {
        Layout::parse(text).unwrap().tabs.remove(0)
    }

    fn words(tab: &Tab) -> Vec<&'static str> {
        tab.panels.iter().map(|p| p.word()).collect()
    }

    #[test]
    fn a_sideways_move_swaps_inside_the_row_and_the_cursor_follows() {
        // Arrange
        let mut t = tab("A=spend,tokens|models");

        // Act
        let to = move_sideways(&mut t, 1, -1);

        // Assert
        assert_eq!(to, Ok(0));
        assert_eq!(words(&t), ["tokens", "spend", "models"]);
        assert_eq!(t.rows, Some(vec![2, 1]));
    }

    #[test]
    fn a_sideways_move_at_the_edge_of_a_row_changes_nothing_and_says_why() {
        // Arrange
        let mut t = tab("A=spend,tokens|models");

        // Act
        let right = move_sideways(&mut t, 1, 1);
        let alone = move_sideways(&mut t, 2, 1);

        // Assert
        assert!(right.is_err() && alone.is_err());
        assert_eq!(words(&t), ["spend", "tokens", "models"]);
    }

    #[test]
    fn a_vertical_move_swaps_with_the_cell_above_and_keeps_the_rows() {
        // Arrange
        let mut t = tab("A=spend,tokens|models");

        // Act
        let to = move_vertically(&mut t, 2, -1);

        // Assert
        assert_eq!(to, Ok(0));
        assert_eq!(words(&t), ["models", "tokens", "spend"]);
        assert_eq!(t.rows, Some(vec![2, 1]));
    }

    #[test]
    fn a_vertical_move_from_a_wide_row_lands_in_the_last_cell_of_a_shorter_one() {
        // Arrange
        let mut t = tab("A=spend,tokens|models");

        // Act
        let down = move_vertically(&mut t, 1, 1);

        // Assert
        assert_eq!(down, Ok(2));
        assert_eq!(words(&t), ["spend", "models", "tokens"]);
    }

    #[test]
    fn a_plain_reorder_keeps_an_automatic_tab_automatic() {
        // Arrange
        let mut t = tab("A=spend,tokens");

        // Act
        let to = move_vertically(&mut t, 1, -1);

        // Assert
        assert_eq!(to, Ok(0));
        assert_eq!(words(&t), ["tokens", "spend"]);
        assert_eq!(t.rows, None);
    }

    #[test]
    fn a_vertical_move_past_the_top_or_bottom_is_refused() {
        // Arrange
        let mut t = tab("A=spend,tokens");

        // Act
        let up = move_vertically(&mut t, 0, -1);
        let down = move_vertically(&mut t, 1, 1);

        // Assert
        assert!(up.unwrap_err().contains("top"));
        assert!(down.unwrap_err().contains("bottom"));
    }

    #[test]
    fn the_width_toggle_splits_a_row_of_two_into_two_rows() {
        // Arrange
        let mut t = tab("A=spend,tokens");
        t.rows = Some(vec![2]);

        // Act
        let to = toggle_width(&mut t, 0);

        // Assert
        assert_eq!(to, Ok(0));
        assert_eq!(t.rows, Some(vec![1, 1]));
    }

    #[test]
    fn the_width_toggle_joins_a_row_of_one_with_the_next_or_the_previous() {
        // Arrange
        let mut next = tab("A=spend|tokens|models");
        let mut previous = tab("A=spend|tokens|models");

        // Act
        toggle_width(&mut next, 0).unwrap();
        toggle_width(&mut previous, 2).unwrap();

        // Assert
        assert_eq!(next.rows, Some(vec![2, 1]));
        assert_eq!(previous.rows, Some(vec![1, 2]));
    }

    #[test]
    fn the_width_toggle_turns_an_automatic_tab_into_an_arranged_one() {
        // Arrange
        let mut t = tab("A=spend,tokens,models");

        // Act
        toggle_width(&mut t, 0).unwrap();

        // Assert
        assert_eq!(t.rows, Some(vec![1, 1, 1]));
    }

    #[test]
    fn the_width_toggle_refuses_a_fifth_row_and_a_tab_over_eight_panels() {
        // Arrange
        let mut four_rows = tab("A=spend,tokens|models|live|sessions");
        let mut nine = tab("A=spend,tokens,models,live,sessions,hourly,burnup,breakdown");
        nine.panels.push(PanelId::Live);
        nine.panels.push(PanelId::Sessions);

        // Act
        let split = toggle_width(&mut four_rows, 0);
        let big = toggle_width(&mut nine, 0);

        // Assert
        assert!(split.is_err() && big.is_err());
        assert_eq!(four_rows.rows, Some(vec![2, 1, 1, 1]));
        assert_eq!(nine.rows, None);
    }

    #[test]
    fn adding_to_an_arranged_tab_fills_the_last_row_then_opens_a_new_one() {
        // Arrange
        let mut t = tab("A=spend,tokens|models");

        // Act
        let first = add(&mut t, PanelId::Live);
        let second = add(&mut t, PanelId::Sessions);

        // Assert
        assert_eq!(first, Ok(3));
        assert_eq!(second, Ok(4));
        assert_eq!(words(&t), ["spend", "tokens", "models", "live", "sessions"]);
        assert_eq!(t.rows, Some(vec![2, 2, 1]));
    }

    #[test]
    fn adding_to_a_full_arranged_row_set_fills_the_first_row_with_room() {
        // Arrange
        let mut t = tab("A=spend|tokens|models|live,sessions");

        // Act
        let at = add(&mut t, PanelId::Burnup);

        // Assert
        assert_eq!(at, Ok(1));
        assert_eq!(
            words(&t),
            ["spend", "burnup", "tokens", "models", "live", "sessions"]
        );
        assert_eq!(t.rows, Some(vec![2, 1, 1, 2]));
    }

    #[test]
    fn the_insert_point_is_the_end_of_an_automatic_tab_and_the_free_place_of_an_arranged_one() {
        // Arrange
        let arranged = tab("A=spend|tokens|models|live,sessions");
        let automatic = tab("A=spend,tokens");

        // Act
        let free = insert_point(&arranged);
        let end = insert_point(&automatic);

        // Assert
        assert_eq!(free, 1);
        assert_eq!(end, 2);
    }

    #[test]
    fn adding_to_an_automatic_tab_appends_and_stays_automatic() {
        // Arrange
        let mut t = tab("A=spend,tokens");

        // Act
        let at = add(&mut t, PanelId::Live);

        // Assert
        assert_eq!(at, Ok(2));
        assert_eq!(words(&t), ["spend", "tokens", "live"]);
        assert_eq!(t.rows, None);
    }

    #[test]
    fn a_tab_takes_eight_panels_automatic_or_arranged_and_refuses_the_ninth() {
        // Arrange
        let order = [
            PanelId::Spend,
            PanelId::Tokens,
            PanelId::Models,
            PanelId::Breakdown,
            PanelId::Live,
            PanelId::Sessions,
            PanelId::Burnup,
            PanelId::Hourly,
        ];
        for arranged in [false, true] {
            let mut t = tab(if arranged {
                "A=spend|tokens"
            } else {
                "A=spend,tokens"
            });

            // Act
            for panel in &order[2..] {
                assert!(add(&mut t, *panel).is_ok(), "{panel:?}");
            }
            let ninth = add(&mut t, PanelId::SpendTotal);

            // Assert
            assert_eq!(t.panels.len(), MAX_TAB_PANELS);
            assert_eq!(ninth, Err("A tab holds at most 8 panels".to_string()));
            assert_eq!(t.panels.len(), 8);
        }
    }

    #[test]
    fn adding_is_refused_for_a_duplicate() {
        // Arrange
        let mut one = tab("A=spend,tokens");

        // Act
        let again = add(&mut one, PanelId::Spend);

        // Assert
        assert!(again.is_err());
        assert_eq!(one.panels.len(), 2);
    }

    #[test]
    fn removing_from_an_arranged_tab_shrinks_its_row_and_drops_an_empty_one() {
        // Arrange
        let mut t = tab("A=spend,tokens|models");

        // Act
        let first = remove(&mut t, 1);
        let second = remove(&mut t, 1);

        // Assert
        assert_eq!(first, Ok(1));
        assert_eq!(second, Ok(0));
        assert_eq!(t.rows, Some(vec![1]));
        assert_eq!(words(&t), ["spend"]);
    }

    #[test]
    fn the_last_panel_of_a_tab_cannot_be_removed() {
        // Arrange
        let mut t = tab("A=spend");

        // Act
        let result = remove(&mut t, 0);

        // Assert
        assert!(result.is_err());
        assert_eq!(words(&t), ["spend"]);
    }

    #[test]
    fn moves_in_an_automatic_tab_skip_the_retired_word_wherever_it_is_listed() {
        // Arrange
        let mut t = tab("A=models,breakdown,projection,hourly");

        // Act
        let down = move_vertically(&mut t, 0, 1);

        // Assert
        assert_eq!(down, Ok(3));
        assert_eq!(words(&t), ["hourly", "breakdown", "projection", "models"]);
        assert!(move_sideways(&mut t, 2, 1).is_err());
    }

    #[test]
    fn the_width_toggle_refuses_a_single_panel_row_with_only_full_rows_beside_it() {
        // Arrange
        let mut t = tab("A=spend,tokens,hourly|models|live,sessions,burnup");

        // Act
        let result = toggle_width(&mut t, 3);

        // Assert
        assert!(result.is_err());
        assert_eq!(t.rows, Some(vec![3, 1, 3]));
    }

    #[test]
    fn a_retired_word_takes_no_cell_and_the_editor_drops_it_on_the_first_change() {
        // Arrange
        let mut t = tab("A=models,breakdown,projection");

        // Act
        let before = grid(&t);
        let added = add(&mut t, PanelId::Hourly);

        // Assert
        assert_eq!(before, vec![vec![0], vec![1]]);
        assert_eq!(added, Ok(2));
        assert_eq!(words(&t), ["models", "breakdown", "hourly"]);
        assert_eq!(t.rows, None);
    }

    #[test]
    fn a_retired_word_does_not_count_toward_the_eight_panels() {
        // Arrange
        let mut t = tab("A=spend,tokens,models,breakdown,live,sessions,burnup,hourly,projection");

        // Act
        let ninth = add(&mut t, PanelId::SpendTotal);

        // Assert
        assert!(ninth.is_err());
        assert_eq!(grid_count(&t), 8);
    }

    #[test]
    fn a_tab_of_only_the_retired_word_keeps_it_beside_a_new_panel() {
        // Arrange
        let mut t = tab("A=projection");

        // Act
        let at = add(&mut t, PanelId::Hourly);

        // Assert
        assert_eq!(at, Ok(1));
        assert_eq!(words(&t), ["projection", "hourly"]);
    }

    #[test]
    fn a_drop_that_breaks_a_limit_is_refused_and_changes_nothing() {
        for (text, from, to, zone, why) in [
            (
                "A=spend,tokens,models|live",
                3,
                0,
                Zone::Left,
                "At most 3 panels in a row",
            ),
            (
                "A=spend,tokens|models|live|sessions",
                1,
                2,
                Zone::Above,
                "At most 4 rows",
            ),
        ] {
            let mut t = tab(text);
            let before = t.clone();

            let refused = drop_on(&mut t, from, to, zone);

            assert_eq!(refused, Err(why.to_string()), "{text}");
            assert_eq!(t, before);
        }
    }

    #[test]
    fn a_drop_takes_an_emptied_row_away() {
        let mut t = tab("A=spend,tokens|models");

        let at = drop_on(&mut t, 2, 0, Zone::Right);

        assert_eq!(at, Ok(1));
        assert_eq!(words(&t), ["spend", "models", "tokens"]);
        assert_eq!(t.rows, Some(vec![3]));
    }

    #[test]
    fn each_zone_lights_up_a_part_inside_its_panel() {
        let rect = Rect::new(10, 5, 41, 9);
        for zone in [
            Zone::Swap,
            Zone::Left,
            Zone::Right,
            Zone::Above,
            Zone::Below,
        ] {
            let part = zone.part_of(rect);
            assert_eq!(part.intersection(rect), part, "{zone:?}");
            assert_eq!(Zone::at(rect, middle(part)), zone, "{zone:?}");
        }
    }

    fn middle(r: Rect) -> Position {
        Position::new(r.x + r.width / 2, r.y + r.height / 2)
    }
}
