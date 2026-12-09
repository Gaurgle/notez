//! The wave that crosses the list pane once a sync finishes `synced`, used
//! by the tree browser and the todo board alike. Ported from pinz's board
//! wave.

use std::time::{Duration, Instant};

use ratatui::prelude::*;

use super::sync::Finished;
use super::theme;

/// How long the wave takes to cross the list pane.
pub(super) const SYNC_WAVE: Duration = Duration::from_millis(500);
/// The redraw interval while the wave runs.
const WAVE_FRAME: Duration = Duration::from_millis(16);
/// How many columns the wave's crest spans.
const WAVE_WIDTH: f64 = 10.0;
/// The colour the crest mixes text toward: the header's `synced` colour.
const WAVE_ACCENT: Color = theme::GREEN;

/// The one wave after a synced vault: when it started. Read at draw time;
/// while it runs the event loop cuts its wait to the next frame with
/// [`SyncWave::wait`] and redraws when [`SyncWave::tick`] says so. Keys
/// neither end it nor wait for it.
#[derive(Debug, Default)]
pub(super) struct SyncWave {
    start: Option<Instant>,
}

impl SyncWave {
    /// Start the wave at `now` when `done` synced the vault
    /// ([`Finished::succeeded`]); any other result leaves the wave as it is.
    pub(super) fn start(&mut self, done: &Finished, now: Instant) {
        if done.succeeded() {
            self.start = Some(now);
        }
    }

    /// How far the wave has crossed at `now` (0..1), or `None` when none runs.
    fn progress(&self, now: Instant) -> Option<f64> {
        let elapsed = now.saturating_duration_since(self.start?);
        (elapsed < SYNC_WAVE).then(|| elapsed.as_secs_f64() / SYNC_WAVE.as_secs_f64())
    }

    /// True when the view should redraw at `now`: the wave runs, or its time
    /// just ran out, which ends it.
    pub(super) fn tick(&mut self, now: Instant) -> bool {
        if self.start.is_none() {
            return false;
        }
        if self.progress(now).is_none() {
            self.start = None;
        }
        true
    }

    /// `wait`, or no longer than the next frame while the wave runs, or no
    /// wait at all once its time is up but [`SyncWave::tick`] has not ended
    /// it yet, so the last frame does not leave text lit.
    pub(super) fn wait(&self, wait: Duration, now: Instant) -> Duration {
        match self.start {
            Some(start) => {
                let left = SYNC_WAVE.saturating_sub(now.saturating_duration_since(start));
                wait.min(WAVE_FRAME).min(left)
            }
            None => wait,
        }
    }

    /// Paint the wave as it stands at `now` over the list pane just drawn
    /// into `area`; nothing when no wave runs.
    pub(super) fn paint(&self, buf: &mut Buffer, area: Rect, now: Instant) {
        if let Some(progress) = self.progress(now) {
            paint_wave(buf, area, progress, WAVE_ACCENT);
        }
    }
}

/// Light the text under the wave: a crest [`WAVE_WIDTH`] columns wide
/// crossing `area` left to right as `progress` runs 0..1, entering and
/// leaving fully outside it. Only cells holding a glyph change, their colour
/// mixed toward `accent` by how near the crest's middle they sit, and bold
/// near the middle, so the text ripples and blank space stays still.
fn paint_wave(buf: &mut Buffer, area: Rect, progress: f64, accent: Color) {
    let area = area.intersection(buf.area);
    let half = WAVE_WIDTH / 2.0;
    let centre = f64::from(area.x) - half + progress * (f64::from(area.width) + WAVE_WIDTH);
    for x in area.left()..area.right() {
        let strength = 1.0 - (f64::from(x) + 0.5 - centre).abs() / half;
        if strength <= 0.0 {
            continue;
        }
        for y in area.top()..area.bottom() {
            let cell = &mut buf[(x, y)];
            if cell.symbol().trim().is_empty() {
                continue;
            }
            cell.fg = theme::mix(cell.fg, accent, strength);
            if strength > 0.5 {
                cell.modifier.insert(Modifier::BOLD);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::header::SyncState;
    use notez_core::sync::AutoSync;

    const LIGHT: Color = Color::Rgb(255, 255, 255);
    const INK: Color = Color::Rgb(0, 0, 0);

    /// A 40 by 4 buffer, every cell `x` in [`INK`], except column 20 and
    /// row 3, which stay blank.
    fn board() -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 4));
        for y in 0..4 {
            for x in 0..40 {
                if x != 20 && y != 3 {
                    buf[(x, y)].set_symbol("x").set_fg(INK);
                }
            }
        }
        buf
    }

    fn finished(result: AutoSync, state: SyncState) -> Finished {
        Finished {
            result,
            state,
            moved: true,
        }
    }

    #[test]
    fn the_wave_changes_no_cell_before_it_enters_or_after_it_leaves() {
        for progress in [0.0, 1.0] {
            let mut buf = board();
            let area = buf.area;
            paint_wave(&mut buf, area, progress, LIGHT);
            assert_eq!(buf, board(), "at {progress}");
        }
    }

    #[test]
    fn halfway_the_wave_lights_only_glyphs_near_the_middle_column() {
        let mut buf = board();
        let area = buf.area;
        paint_wave(&mut buf, area, 0.5, LIGHT);
        let before = board();
        for y in 0..4 {
            for x in 0..40u16 {
                let (cell, old) = (&buf[(x, y)], &before[(x, y)]);
                let glyph = !old.symbol().trim().is_empty();
                let near = (15..25).contains(&x);
                if glyph && near {
                    assert_ne!(cell.fg, INK, "({x}, {y}) lit");
                } else {
                    assert_eq!(cell, old, "({x}, {y}) left alone");
                }
            }
        }
        assert!(buf[(19, 0)].modifier.contains(Modifier::BOLD), "the crest is bold");
        assert!(!buf[(15, 0)].modifier.contains(Modifier::BOLD), "its edge is not");
    }

    #[test]
    fn the_wave_stays_inside_the_list_pane() {
        let pane = Rect::new(5, 1, 20, 2);
        let wave = SyncWave {
            start: Some(Instant::now()),
        };
        for step in 0..=10u32 {
            let mut buf = board();
            let at = wave.start.unwrap() + SYNC_WAVE * step / 10;
            wave.paint(&mut buf, pane, at);
            let before = board();
            let mut lit = 0;
            for y in 0..4 {
                for x in 0..40 {
                    if buf[(x, y)] != before[(x, y)] {
                        assert!(pane.contains(Position::new(x, y)), "({x}, {y}) at step {step}");
                        lit += 1;
                    }
                }
            }
            if step == 5 {
                assert!(lit > 0, "the wave shows halfway");
            }
        }
    }

    #[test]
    fn the_wave_runs_only_after_a_synced_vault() {
        let t0 = Instant::now();
        let quiet = [
            finished(AutoSync::Idle, SyncState::Offline),
            finished(AutoSync::Idle, SyncState::NoUpstream),
            finished(AutoSync::Stopped("conflict".into()), SyncState::Stopped),
        ];
        for done in &quiet {
            let mut wave = SyncWave::default();
            wave.start(done, t0);
            assert!(!wave.tick(t0), "{:?} starts no wave", done.state);
        }
        for done in [
            finished(AutoSync::Done, SyncState::Synced),
            finished(AutoSync::Idle, SyncState::Synced),
        ] {
            let mut wave = SyncWave::default();
            wave.start(&done, t0);
            assert!(wave.tick(t0), "{:?} starts the wave", done.result);
        }
    }

    #[test]
    fn the_wave_runs_once_for_its_time_then_ends() {
        let t0 = Instant::now();
        let mut wave = SyncWave::default();
        assert_eq!(wave.wait(Duration::from_secs(1), t0), Duration::from_secs(1));
        wave.start(&finished(AutoSync::Done, SyncState::Synced), t0);
        assert_eq!(wave.wait(Duration::from_secs(1), t0), WAVE_FRAME);
        let half = t0 + SYNC_WAVE / 2;
        assert!(wave.tick(half), "it redraws while it runs");
        // A failed sync that lands meanwhile neither ends nor restarts it.
        wave.start(&finished(AutoSync::Idle, SyncState::Offline), half);
        assert_eq!(wave.start, Some(t0));
        let end = t0 + SYNC_WAVE;
        assert_eq!(wave.wait(Duration::from_secs(1), end), Duration::ZERO);
        assert!(wave.tick(end), "the last redraw clears it");
        assert!(!wave.tick(end), "then it is over");
        assert_eq!(wave.wait(Duration::from_secs(1), end), Duration::from_secs(1));
    }
}
