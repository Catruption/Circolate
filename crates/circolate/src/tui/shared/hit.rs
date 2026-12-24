//! Mouse hit-testing and dispatch.  Hit-tests return a `HitAction`
//! describing *what* was clicked; `dispatch` is the single place that
//! turns a click into a state mutation.  Views are responsible only for
//! populating `RenderState::tracker_hit` / `vertical_hit` / `spiral`
//! / `notch` / `queue_placed` each frame — they never mutate anything
//! in response to a mouse event themselves.
//!
//! ## Focus policy
//!
//! Clicking anywhere inside the queue box focuses the queue.  Clicking
//! on a text line also places the cursor there.  Clicking outside the
//! box (in `app.rs::handle_mouse`) clears focus.  Esc inside the queue
//! handler clears focus.
//!
//! ## Mute policy
//!
//! Mute and solo are only reachable from headers:
//!
//! * left-click a header → toggle solo
//! * right-click a header → toggle part mute
//! * double-click a header → clear all mutes (handled in `app.rs`)
//!
//! Note-level mute and "clicking a note solos its part" were removed
//! from note dispatch.  Clicking a note now seeks and nothing else.
//!
//! ## Chain marker
//!
//! When a part has an insert chain, its header carries an `@` / `↴`
//! marker at the far right.  Left-click toggles expanded state;
//! right-click bypasses the whole chain.  Expanded shim labels are
//! individually right-clickable.  Marker clicks are intercepted before
//! the header's solo/mute path so clicking `@` never solos the part.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crossterm::event::{MouseButton, MouseEvent};

use crate::mixer::mute::{self, ShimKey};
use crate::player::{Project, Transport};
use crate::tui::state::{
    GUTTER_W, NotchTag, RenderState, TEXT_W, VerticalRow, VISIBLE_LINES,
};

pub enum HitAction {
    /// A spiral cell was clicked.  `measure` is the measure index the
    /// cell represents; if `measures_per_cell > 1` the same measure is
    /// hit for every cell in the bundle.
    SpiralMeasure { measure: usize },
    /// A part label / column header was clicked.  Left = solo toggle,
    /// right = mute toggle.  Clicking a header also unfocuses the
    /// queue's text input — this is the only mouse action that does.
    PartLabel { path: String },
    /// A note body was clicked.  `block_line` and `start_row` identify
    /// the note for seeking.  Left-click seeks to the note's start;
    /// nothing else changes.  Mute and solo are header-only.
    Note { path: String, block_line: usize, start_row: i64 },
    /// A waveform row was clicked.  `fraction` is the horizontal click
    /// position across the view's inner width, already normalised.
    Waveform { path: String, line: usize, fraction: f64 },
    /// A clickable segment of the status notch was clicked.  Covers
    /// `?` (help), `⇅` (settings), `Σ` (analysis), and `⏱` (perf).
    Notch { tag: NotchTag },
    /// The `@` / `↴` chain marker was clicked.  Left toggles expanded,
    /// right bypasses (or restores) every shim in `keys`.
    ChainToggle { path: String, keys: Vec<ShimKey> },
    /// One expanded shim label was right-clicked; toggle just that shim.
    ShimToggle { key: ShimKey },
    /// A click landed inside the queue box but not on a specific target
    /// (border, spiral cell, gap between lines).  `app.rs::handle_mouse`
    /// uses this to focus the queue without placing a cursor.
    QueueConsume,
    /// Rewind (`◀`) transport button.
    QueueRewind,
    /// Play (`▶`) transport button.
    QueuePlay,
    /// A buffer line was clicked.  `row` is the absolute line index
    /// (already offset by `first_line`), `col` is the cursor column
    /// within the text field (0 = first character).
    QueueLine { row: usize, col: usize },
    /// The gutter `[0]` was clicked.  Cycles the loop count.
    QueueGutter { row: usize },
}

pub fn hit_from_spiral(state: &RenderState, m: MouseEvent) -> Option<HitAction> {
    let spiral = state.spiral.as_ref()?;
    let r = spiral.rect;

    if r.width > 0
        && r.height > 0
        && m.column >= r.x
        && m.row >= r.y
        && m.column < r.x + r.width
        && m.row < r.y + r.height
        {
            let lx = (m.column - r.x) as usize;
            let ly = (m.row - r.y) as usize;
            let gw = spiral.layout.grid_w as usize;
            if let Some(measure) = spiral.layout.map.get(ly * gw + lx).copied().flatten() {
                return Some(HitAction::SpiralMeasure { measure });
            }
        }

        let (x0, cols, y) = spiral.layout.tape_span(r.x, r.y)?;
        if m.row != y || m.column < x0 {
            return None;
        }
        let j = (m.column - x0) as usize;
        if j >= cols {
            return None;
        }
        let (measure, _) = spiral.layout.tape_cell_measures(cols, j);
        Some(HitAction::SpiralMeasure { measure })
}

pub fn hit_from_vertical(state: &RenderState, m: MouseEvent) -> Option<HitAction> {
    let hit = state.vertical_hit.as_ref()?;
    let inner = hit.inner;
    if m.column < inner.x
        || m.row < inner.y
        || m.column >= inner.x + inner.width
        || m.row >= inner.y + inner.height
        {
            return None;
        }
        let rel_x = m.column - inner.x;
    let rel_y = m.row - inner.y;
    let row = hit.rows.iter().find(|(y, _)| *y == rel_y)?.1.clone();
    match row {
        VerticalRow::Label { path, marker_x, shim_keys, shim_spans } => {
            let on_marker = marker_x.map_or(false, |(mx0, mx1)| {
                rel_x >= mx0 && rel_x < mx1
            });
            if on_marker {
                Some(HitAction::ChainToggle { path, keys: shim_keys })
            } else if let Some((_, _, key)) = shim_spans.into_iter().find(
                |(x0, x1, _)| rel_x >= *x0 && rel_x < *x1,
            ) {
                Some(HitAction::ShimToggle { key })
            } else {
                Some(HitAction::PartLabel { path })
            }
        }
        VerticalRow::Shim { spans } => spans.into_iter().find(
            |(x0, x1, _)| rel_x >= *x0 && rel_x < *x1,
        ).map(|(_, _, key)| HitAction::ShimToggle { key }),
        VerticalRow::Event { path, block_line, start_row } => {
            Some(HitAction::Note { path, block_line, start_row })
        }
        VerticalRow::Waveform { path, line } => Some(HitAction::Waveform {
            path,
            line,
            fraction: (rel_x as f64) / (inner.width.max(1) as f64),
        }),
    }
}

pub fn hit_from_horizontal(state: &RenderState, m: MouseEvent) -> Option<HitAction> {
    let hit = state.tracker_hit.as_ref()?;
    let inner = hit.inner;
    if m.column < inner.x
        || m.row < inner.y
        || m.column >= inner.x + inner.width
        || m.row >= inner.y + inner.height
        {
            return None;
        }
        let rel_x = m.column - inner.x;
    let rel_y = m.row - inner.y;
    for col in &hit.columns {
        if rel_x < col.x_start || rel_x >= col.x_start + col.width {
            continue;
        }
        if rel_y == col.header_y {
            if let Some((mx0, mx1)) = col.marker_x {
                if rel_x >= mx0 && rel_x < mx1 {
                    return Some(HitAction::ChainToggle {
                        path: col.path.clone(),
                        keys: col.shim_keys.clone(),
                    });
                }
            }
            return Some(HitAction::PartLabel { path: col.path.clone() });
        }
        let row_idx = (rel_y - col.header_y - 1) as usize;
        if let Some(key) = col.shim_rows.get(row_idx).and_then(|k| k.clone()) {
            return Some(HitAction::ShimToggle { key });
        }
        let Some((block_line, start_row)) = col.rows.get(row_idx).copied().flatten() else {
            return None;
        };
        return Some(HitAction::Note {
            path: col.path.clone(),
                    block_line,
                    start_row,
        });
    }
    None
}

pub fn hit_from_notch(state: &RenderState, m: MouseEvent) -> Option<HitAction> {
    let p = state.notch.as_ref()?;
    for (tag, r) in &p.rects {
        if m.column >= r.x
            && m.column < r.x + r.width
            && m.row >= r.y
            && m.row < r.y + r.height
            {
                return Some(HitAction::Notch { tag: *tag });
            }
    }
    None
}

/// Queue box hit-testing.  Mirrors the `Placed` struct returned by
/// `widgets::queue::render`:
///
/// * click outside `box_rect` → `None` (fall through to other views)
/// * click on `rewind` → `QueueRewind`
/// * click on `play` → `QueuePlay`
/// * click anywhere on a buffer line's row → `QueueLine` (gutter and
///   text both work; the cursor column is clamped)
/// * any other click inside the box → `QueueConsume` (event swallowed
///   and queue focused)
pub fn hit_from_queue(state: &RenderState, m: MouseEvent) -> Option<HitAction> {
    let q = state.queue_placed.as_ref()?;
    let r = q.box_rect;
    if m.column < r.x
        || m.column >= r.x + r.width
        || m.row < r.y
        || m.row >= r.y + r.height
        {
            return None;
        }

        // The spiral is drawn inside box_rect, but the spiral widget owns
        // its own hit-testing. If the click landed on the spiral's rect,
        // don't consume it — let the caller fall through to hit_from_spiral.
        if m.column >= q.spiral.x
            && m.column < q.spiral.x + q.spiral.width
            && m.row >= q.spiral.y
            && m.row < q.spiral.y + q.spiral.height
            {
                return None;
            }

            let in_rect = |rr: ratatui::layout::Rect| {
                m.column >= rr.x
                && m.column < rr.x + rr.width
                && m.row >= rr.y
                && m.row < rr.y + rr.height
            };

            if in_rect(q.rewind) {
                return Some(HitAction::QueueRewind);
            }
            if in_rect(q.play) {
                return Some(HitAction::QueuePlay);
            }
        if in_rect(q.lines) {
            let rel_y = (m.row - q.lines.y) as usize;
            if rel_y < VISIBLE_LINES {
                let row = q.first_line + rel_y;
                let rel_x = m.column.saturating_sub(q.lines.x);
                if rel_x < GUTTER_W {
                    return Some(HitAction::QueueGutter { row });
                } else {
                    let col = ((rel_x - GUTTER_W) as usize)
                    .min(TEXT_W.saturating_sub(1) as usize);
                    return Some(HitAction::QueueLine { row, col });
                }
            }
        }
        Some(HitAction::QueueConsume)
}

/// Seek to a note given its (block_line, start_row).  Shared by the
/// vertical and horizontal note-click paths.
fn seek_to_note(
    tp: &Arc<Transport>,
    p: &Project,
    state: &mut RenderState,
    block_line: usize,
    start_row: i64,
) {
    let measure_samples = p.line_measure_samples(block_line).max(1);
    let rpmeasure = p.rows_per_measure().max(1.0);
    let block_start = p.line_start_sample(block_line);
    let offset = ((start_row as f64) / rpmeasure * (measure_samples as f64)) as i64;
    tp.seek_to.store(block_start + offset, Ordering::Release);
    state.player.last_loop_check_measure = None;
}

pub(crate) fn dispatch(
    action: HitAction,
    button: MouseButton,
    tp: &Arc<Transport>,
    p: &Project,
    state: &mut RenderState,
) {
    match action {
        HitAction::SpiralMeasure { measure } => match button {
            MouseButton::Left => {
                let sample = p.line_start_sample(measure);
                tp.seek_to.store(sample, Ordering::Release);
                state.player.last_loop_check_measure = None;
            }
            MouseButton::Right => {
                if !state.player.loop_measures.remove(&measure) {
                    state.player.loop_measures.insert(measure);
                }
                if !state.player.loop_measures.is_empty() {
                    state.player.loop_enabled = true;
                }
                state.player.last_loop_check_measure = None;
            }
            _ => {}
        },
        HitAction::PartLabel { path } => {
            match button {
                MouseButton::Left => mute::toggle_solo(&path),
                MouseButton::Right => mute::toggle_part_mute(&path),
                _ => {}
            }
        }
        HitAction::Note { block_line, start_row, .. } => {
            if button == MouseButton::Left {
                seek_to_note(tp, p, state, block_line, start_row);
            }
        }
        HitAction::Waveform { path: _, line, fraction } => {
            if button != MouseButton::Left {
                return;
            }
            let measure_samples = p.line_measure_samples(line).max(1);
            let block_start = p.line_start_sample(line);
            let offset = (fraction * measure_samples as f64) as i64;
            tp.seek_to.store(block_start + offset, Ordering::Release);
            state.player.last_loop_check_measure = None;
        }
        HitAction::Notch { tag } => {
            if button != MouseButton::Left {
                return;
            }
            match tag {
                NotchTag::Help => {
                    state.player.show_help = !state.player.show_help;
                    if state.player.show_help {
                        state.player.show_config = false;
                        state.player.show_analysis = false;
                        state.player.show_perf = false;
                    }
                }
                // Inside `dispatch`:
                NotchTag::Mixer => {
                    state.player.show_mixer = !state.player.show_mixer;
                    if state.player.show_mixer {
                        state.player.show_help = false;
                        state.player.show_config = false;
                        state.player.show_analysis = false;
                    }
                }
                NotchTag::Settings => {
                    if state.player.show_config {
                        state.player.show_config = false;
                    } else {
                        state.config_ui.open(&state.settings);
                        state.player.show_config = true;
                        state.player.show_help = false;
                        state.player.show_analysis = false;
                        state.player.show_perf = false;
                    }
                }
                NotchTag::Analysis => {
                    if state.player.show_analysis {
                        state.player.show_analysis = false;
                    } else {
                        state.player.show_analysis = true;
                        state.player.show_help = false;
                        state.player.show_config = false;
                        state.player.show_perf = false;
                    }
                }
                NotchTag::Perf => {
                    state.player.show_perf = !state.player.show_perf;
                    if state.player.show_perf {
                        state.player.show_help = false;
                        state.player.show_config = false;
                        state.player.show_analysis = false;
                    }
                }
            }
        }
        HitAction::ChainToggle { path, keys } => match button {
            MouseButton::Left => {
                if !state.expanded_chains.remove(&path) {
                    state.expanded_chains.insert(path);
                }
            }
            MouseButton::Right => mute::toggle_shim_chain(&keys),
            _ => {}
        },
        HitAction::ShimToggle { key } => {
            if button == MouseButton::Right {
                mute::toggle_shim(&key);
            }
        },
        // Queue actions need the `MouseEventKind` (Down vs Drag) and
        // call functions that live in `app.rs`, so they're handled there.
        // These arms exist only so the match is exhaustive.
        HitAction::QueueConsume
        | HitAction::QueueLine { .. }
        | HitAction::QueueRewind
        | HitAction::QueuePlay
        | HitAction::QueueGutter { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32};

    use crossterm::event::{KeyModifiers, MouseEventKind};
    use ratatui::layout::Rect;

    use super::*;
    use crate::player::transport::Transport;
    use crate::tui::config::Config;
    use crate::tui::state::{QueueState, TrackerColumnHit, TrackerHit, VerticalHit};

    fn mouse(column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn setup(target: &str) -> (RenderState, ShimKey) {
        let key = ShimKey { line: 7, target: target.to_string() };
        let mut state = RenderState::new(QueueState::new(), Config::default().resolve());
        state.vertical_hit = Some(VerticalHit {
            inner: Rect::new(0, 0, 80, 24),
            rows: vec![
                (0, VerticalRow::Label {
                    path: "part".into(),
                    marker_x: Some((20, 21)),
                    shim_keys: vec![key.clone()],
                    shim_spans: vec![(22, 30, key.clone())],
                }),
                (1, VerticalRow::Shim { spans: vec![(0, 8, key.clone())] }),
            ],
        });
        (state, key)
    }

    fn transport() -> Arc<Transport> {
        Arc::new(Transport {
            speed: AtomicI64::new(0),
            seek_to: AtomicI64::new(0),
            position: AtomicI64::new(0),
            done: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            active_voices: AtomicI64::new(0),
            loaded_lines: AtomicI64::new(0),
            reload_count: AtomicI64::new(0),
            loop_next: AtomicBool::new(false),
            loop_wraps: AtomicI64::new(0),
            stereo_width: AtomicU32::new(0),
        })
    }

    #[test]
    fn vertical_marker_and_expanded_shim_hit_the_right_target() {
        let (state, key) = setup("HitTestVertical");
        assert!(matches!(
            hit_from_vertical(&state, mouse(20, 0)),
            Some(HitAction::ChainToggle { keys, .. }) if keys == vec![key.clone()]
        ));
        assert!(matches!(
            hit_from_vertical(&state, mouse(23, 0)),
            Some(HitAction::ShimToggle { key: k }) if k == key
        ));
        assert!(matches!(
            hit_from_vertical(&state, mouse(2, 1)),
            Some(HitAction::ShimToggle { key: k }) if k == key
        ));
        assert!(matches!(hit_from_vertical(&state, mouse(40, 0)), Some(HitAction::PartLabel { .. })));
    }

    #[test]
    fn horizontal_expanded_shim_and_marker_hit_correctly() {
        let key = ShimKey { line: 9, target: "HitTestHorizontal".into() };
        let mut state = RenderState::new(QueueState::new(), Config::default().resolve());
        state.tracker_hit = Some(TrackerHit {
            inner: Rect::new(0, 0, 80, 24),
            columns: vec![TrackerColumnHit {
                path: "part".into(),
                x_start: 0,
                width: 20,
                header_y: 0,
                rows: vec![None, None],
                shim_rows: vec![Some(key.clone()), None],
                marker_x: Some((18, 19)),
                shim_keys: vec![key.clone()],
            }],
        });
        assert!(matches!(
            hit_from_horizontal(&state, mouse(18, 0)),
            Some(HitAction::ChainToggle { keys, .. }) if keys == vec![key.clone()]
        ));
        assert!(matches!(
            hit_from_horizontal(&state, mouse(2, 1)),
            Some(HitAction::ShimToggle { key: k }) if k == key
        ));
    }

    #[test]
    fn right_clicking_marker_bypasses_and_restores_the_chain() {
        let (mut state, key) = setup("HitTestMarkerBypass");
        let project = Project::empty(44100);
        let tp = transport();
        assert!(mute::is_shim_enabled(&key));

        let action = hit_from_vertical(&state, mouse(20, 0)).expect("marker hit");
        dispatch(action, MouseButton::Right, &tp, &project, &mut state);
        assert!(!mute::is_shim_enabled(&key));
        let action = hit_from_vertical(&state, mouse(20, 0)).expect("marker hit");
        dispatch(action, MouseButton::Right, &tp, &project, &mut state);
        assert!(mute::is_shim_enabled(&key));
    }
}
