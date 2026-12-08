//! The todo board preview's motion. Two moves, both short and never looped:
//!
//! - The glide: the cursor moves to another todo in the same file, and the
//!   highlight band slides to its rows while the scroll follows. It glows
//!   in flight and settles to the normal highlight as it lands, so even a
//!   one-row move reads as motion.
//! - The reveal: the preview shows a file it did not show a frame ago (the
//!   board opens, the preview unfolds, the cursor crosses into another
//!   store), and its lines resolve top-down out of the background.
//!
//! The card's two bars also tween: the file's bar and the meter of the
//! main task under the cursor fill from empty on a reveal, and grow or
//! shrink when a check changes them or the cursor moves to another task.
//!
//! Read at draw time. While a move lasts, the event loop cuts its wait to
//! the next frame with [`PreviewMotion::wait`] and redraws when
//! [`PreviewMotion::tick`] says so, as for the copy flash.

use std::ops::Range;
use std::time::{Duration, Instant};

use ratatui::prelude::*;

use super::theme;

/// How long the highlight band takes to glide to the next todo.
pub(super) const GLIDE: Duration = Duration::from_millis(240);
/// How long one line of the reveal takes to resolve.
pub(super) const REVEAL_FADE: Duration = Duration::from_millis(220);
/// The longest delay between two lines of the reveal.
pub(super) const REVEAL_STEP: Duration = Duration::from_millis(22);
/// The cap on the reveal's whole stagger, so a tall pane is no slower.
pub(super) const REVEAL_SPREAD: Duration = Duration::from_millis(280);
/// How long the progress bar takes to reach new counts.
pub(super) const BAR: Duration = Duration::from_millis(450);
/// The redraw interval while a move is live.
pub(super) const FRAME: Duration = Duration::from_millis(16);

/// A highlight band in content rows: where its top is and how many rows it
/// covers. Fractional while it glides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Band {
    pub(super) top: f64,
    pub(super) height: f64,
}

impl Band {
    pub(super) fn of(rows: &Range<usize>) -> Self {
        Band {
            top: rows.start as f64,
            height: rows.len() as f64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Move {
    Glide {
        from: Option<Band>,
        from_scroll: f64,
    },
    Reveal {
        step: Duration,
        total: Duration,
    },
}

/// What one frame draws: the band and scroll to show, and whether the
/// band glides (drawn over unlit rows) or the lines resolve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Frame {
    pub(super) band: Option<Band>,
    pub(super) scroll: u16,
    pub(super) gliding: bool,
    /// How far the glide has landed, 0..=1: the band's glow fades with it.
    pub(super) landed: f64,
    /// Time into a reveal and its delay between lines.
    pub(super) reveal: Option<(Duration, Duration)>,
}

/// The live move, if any, and what the last frame showed, so the next
/// glide starts where the eye is.
#[derive(Debug, Default)]
pub(super) struct PreviewMotion {
    live: Option<(Instant, Move)>,
    shown_band: Option<Band>,
    shown_scroll: f64,
    bar: Tween,
    meter: Tween,
}

/// One bar's tween between shares (done, almost): when it started and the
/// shares it started from, where it is going, and what the last frame
/// showed.
#[derive(Debug, Default)]
struct Tween {
    live: Option<(Instant, (f64, f64))>,
    to: (f64, f64),
    shown: (f64, f64),
}

impl Tween {
    /// The shares at `now` on the way to `target`. A new target starts a
    /// tween from what the last frame showed.
    fn at(&mut self, target: (f64, f64), now: Instant) -> (f64, f64) {
        if target != self.to {
            self.live = Some((now, self.shown));
            self.to = target;
        }
        let shown = match self.live {
            Some((start, from)) => {
                let t = ease_out(
                    now.saturating_duration_since(start).as_secs_f64() / BAR.as_secs_f64(),
                );
                (lerp(from.0, target.0, t), lerp(from.1, target.1, t))
            }
            None => target,
        };
        self.shown = shown;
        shown
    }

    /// Fill from empty, starting at `now`.
    fn refill(&mut self, now: Instant) {
        self.live = Some((now, (0.0, 0.0)));
        self.shown = (0.0, 0.0);
    }

    /// `Some(true)` while the tween runs, `Some(false)` once its time is up
    /// but it has not been ended, `None` with no tween.
    fn running(&self, now: Instant) -> Option<bool> {
        self.live
            .map(|(start, _)| now.saturating_duration_since(start) < BAR)
    }
}

impl PreviewMotion {
    /// Glide from what the last frame showed to the next frame's target.
    /// A live reveal runs on: the band lands on the resolving file at once.
    pub(super) fn glide(&mut self, now: Instant) {
        if matches!(self.elapsed(now), Some((_, Move::Reveal { .. }))) {
            return;
        }
        let from = Move::Glide {
            from: self.shown_band,
            from_scroll: self.shown_scroll,
        };
        self.live = Some((now, from));
    }

    /// Resolve a pane `rows` lines tall top-down, starting at `now`.
    pub(super) fn reveal(&mut self, rows: u16, now: Instant) {
        let gaps = u32::from(rows.saturating_sub(1)).max(1);
        let step = REVEAL_STEP.min(REVEAL_SPREAD / gaps);
        let total = step * u32::from(rows.saturating_sub(1)) + REVEAL_FADE;
        self.live = Some((now, Move::Reveal { step, total }));
        self.bar.refill(now);
        self.meter.refill(now);
    }

    /// End any move; the next frame shows its target at once.
    pub(super) fn clear(&mut self) {
        self.live = None;
    }

    /// The band the last frame showed.
    pub(super) fn shown_band(&self) -> Option<Band> {
        self.shown_band
    }

    fn elapsed(&self, now: Instant) -> Option<(Duration, Move)> {
        let (start, mv) = self.live?;
        let elapsed = now.saturating_duration_since(start);
        let length = match mv {
            Move::Glide { .. } => GLIDE,
            Move::Reveal { total, .. } => total,
        };
        (elapsed < length).then_some((elapsed, mv))
    }

    /// The frame at `now` for a target `band` and `scroll` (at most `max`),
    /// remembered as what is shown.
    pub(super) fn frame(
        &mut self,
        band: Option<Band>,
        scroll: u16,
        max: u16,
        now: Instant,
    ) -> Frame {
        let mut out = Frame {
            band,
            scroll,
            gliding: false,
            landed: 1.0,
            reveal: None,
        };
        match self.elapsed(now) {
            Some((elapsed, Move::Glide { from, from_scroll })) => {
                let t = ease_out(elapsed.as_secs_f64() / GLIDE.as_secs_f64());
                out.band = match (from, band) {
                    (Some(a), Some(b)) => Some(Band {
                        top: lerp(a.top, b.top, t),
                        height: lerp(a.height, b.height, t),
                    }),
                    (_, target) => target,
                };
                let at = lerp(from_scroll, f64::from(scroll), t).round().max(0.0);
                out.scroll = (at as u16).min(max);
                out.gliding = true;
                out.landed = t;
            }
            Some((elapsed, Move::Reveal { step, .. })) => out.reveal = Some((elapsed, step)),
            None => {}
        }
        self.shown_band = out.band;
        self.shown_scroll = f64::from(out.scroll);
        out
    }

    /// The file bar's shares at `now` on the way to `target` (done,
    /// almost).
    pub(super) fn bar(&mut self, target: (f64, f64), now: Instant) -> (f64, f64) {
        self.bar.at(target, now)
    }

    /// The task meter's shares at `now` on the way to `target`.
    pub(super) fn meter(&mut self, target: (f64, f64), now: Instant) -> (f64, f64) {
        self.meter.at(target, now)
    }

    /// The bars' state as [`Tween::running`]: running when either runs,
    /// else ended when either has ended.
    fn bars(&self, now: Instant) -> Option<bool> {
        match (self.bar.running(now), self.meter.running(now)) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (None, None) => None,
            _ => Some(false),
        }
    }

    /// True when the view should redraw at `now`: a move or the bar is
    /// live, or its time just ran out, which ends it.
    pub(super) fn tick(&mut self, now: Instant) -> bool {
        let bar = self.bars(now);
        for tween in [&mut self.bar, &mut self.meter] {
            if tween.running(now) == Some(false) {
                tween.live = None;
            }
        }
        if self.live.is_none() {
            return bar.is_some();
        }
        if self.elapsed(now).is_none() {
            self.live = None;
        }
        true
    }

    /// `wait`, or no longer than the next frame while a move or the bar
    /// lasts, or no wait at all once its time is up but
    /// [`PreviewMotion::tick`] has not ended it yet, so the last frame lands
    /// exactly on the target.
    pub(super) fn wait(&self, wait: Duration, now: Instant) -> Duration {
        let bars = self.bars(now);
        if bars == Some(true) || self.elapsed(now).is_some() {
            wait.min(FRAME)
        } else if bars == Some(false) || self.live.is_some() {
            Duration::ZERO
        } else {
            wait
        }
    }
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Cubic ease-out: a confident start that settles onto the target.
fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// How far screen row `row` of a reveal has resolved, `elapsed` into it
/// with `step` between lines: 0 before its turn, 1 once it is done.
pub(super) fn reveal_fraction(elapsed: Duration, step: Duration, row: u32) -> f64 {
    let Some(into) = elapsed.checked_sub(step * row) else {
        return 0.0;
    };
    ease_out(into.as_secs_f64() / REVEAL_FADE.as_secs_f64())
}

/// `line` resolved `fraction` of the way out of the background: every
/// colour it draws mixed from [`theme::BASE`] toward its own. Unset text
/// colours resolve toward [`theme::TEXT`].
pub(super) fn fade_line(mut line: Line<'static>, fraction: f64) -> Line<'static> {
    if fraction >= 1.0 {
        return line;
    }
    let line_fg = line.style.fg.unwrap_or(theme::TEXT);
    if let Some(bg) = line.style.bg {
        line.style.bg = Some(theme::mix(theme::BASE, bg, fraction));
    }
    line.style.fg = Some(theme::mix(theme::BASE, line_fg, fraction));
    for span in &mut line.spans {
        let fg = span.style.fg.unwrap_or(line_fg);
        span.style.fg = Some(theme::mix(theme::BASE, fg, fraction));
        if let Some(bg) = span.style.bg {
            span.style.bg = Some(theme::mix(theme::BASE, bg, fraction));
        }
    }
    line
}

/// Paint a gliding `band` into `area` (the pane's inner rect, showing
/// content from row `scroll`) under the glyphs' own colours: in
/// [`theme::SURFACE2`] at take-off, settling to [`theme::selected`]'s
/// background as it has `landed`. A row the band only partly covers takes
/// a background mixed toward it by how much it covers, so the edges slide.
pub(super) fn paint_band(buf: &mut Buffer, area: Rect, band: Band, scroll: u16, landed: f64) {
    let Some(rest_bg) = theme::selected().bg else {
        return;
    };
    let band_bg = theme::mix(theme::SURFACE2, rest_bg, landed);
    let top = band.top - f64::from(scroll);
    let bottom = top + band.height.max(1.0);
    for y in 0..area.height {
        let (row_top, row_bottom) = (f64::from(y), f64::from(y) + 1.0);
        let cover = (bottom.min(row_bottom) - top.max(row_top)).clamp(0.0, 1.0);
        if cover <= 0.0 {
            continue;
        }
        let bg = theme::mix(theme::BASE, band_bg, cover);
        buf.set_style(
            Rect::new(area.x, area.y + y, area.width, 1),
            Style::default().bg(bg),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_starts_where_the_last_frame_was_and_lands_on_the_target() {
        let t0 = Instant::now();
        let mut motion = PreviewMotion::default();
        let first = Band {
            top: 2.0,
            height: 1.0,
        };
        motion.frame(Some(first), 0, 50, t0);

        let target = Band {
            top: 10.0,
            height: 2.0,
        };
        motion.glide(t0);
        let start = motion.frame(Some(target), 6, 50, t0);
        assert!(start.gliding);
        assert_eq!(start.band, Some(first));
        assert_eq!(start.scroll, 0);

        let mid = motion.frame(Some(target), 6, 50, t0 + GLIDE / 2);
        let top = mid.band.unwrap().top;
        assert!(top > 2.0 && top < 10.0, "{top}");

        let end = t0 + GLIDE;
        assert!(motion.tick(end), "the last frame redraws");
        assert!(!motion.tick(end), "and then the glide is over");
        let landed = motion.frame(Some(target), 6, 50, end);
        assert!(!landed.gliding);
        assert_eq!((landed.band, landed.scroll), (Some(target), 6));
    }

    #[test]
    fn a_glide_does_not_cut_a_live_reveal_short() {
        let t0 = Instant::now();
        let mut motion = PreviewMotion::default();
        motion.reveal(10, t0);
        motion.glide(t0 + FRAME);
        let f = motion.frame(
            Some(Band {
                top: 4.0,
                height: 1.0,
            }),
            0,
            9,
            t0 + FRAME,
        );
        assert!(!f.gliding);
        assert!(f.reveal.is_some());
    }

    #[test]
    fn the_bar_fills_on_a_reveal_and_tweens_to_new_counts() {
        let t0 = Instant::now();
        let mut motion = PreviewMotion::default();
        motion.reveal(10, t0);
        assert_eq!(motion.bar((0.5, 0.0), t0), (0.0, 0.0));
        let mid = motion.bar((0.5, 0.0), t0 + BAR / 2).0;
        assert!(mid > 0.0 && mid < 0.5, "{mid}");
        assert_eq!(motion.bar((0.5, 0.0), t0 + BAR), (0.5, 0.0));

        let t1 = t0 + BAR * 2;
        assert!(motion.tick(t1), "the ended tween redraws once");
        motion.bar((0.75, 0.0), t1);
        assert!(motion.wait(Duration::from_secs(1), t1) <= FRAME);
        let grown = motion.bar((0.75, 0.0), t1 + BAR / 2).0;
        assert!(grown > 0.5 && grown < 0.75, "{grown}");
    }

    #[test]
    fn the_task_meter_tweens_apart_from_the_file_bar() {
        let t0 = Instant::now();
        let mut motion = PreviewMotion::default();
        motion.bar((0.5, 0.0), t0);
        motion.meter((0.25, 0.0), t0);
        let t1 = t0 + BAR * 2;
        motion.tick(t1);
        assert_eq!(motion.bar((0.5, 0.0), t1), (0.5, 0.0));
        assert_eq!(motion.meter((0.25, 0.0), t1), (0.25, 0.0));

        // The cursor moves to another main task: only the meter moves.
        motion.meter((1.0, 0.0), t1);
        let mid = motion.meter((1.0, 0.0), t1 + BAR / 2).0;
        assert!(mid > 0.25 && mid < 1.0, "{mid}");
        assert_eq!(motion.bar((0.5, 0.0), t1 + BAR / 2), (0.5, 0.0));
        assert!(motion.wait(Duration::from_secs(1), t1 + BAR / 2) <= FRAME);
    }

    #[test]
    fn clear_shows_the_target_at_once() {
        let t0 = Instant::now();
        let mut motion = PreviewMotion::default();
        motion.frame(
            Some(Band {
                top: 0.0,
                height: 1.0,
            }),
            0,
            9,
            t0,
        );
        motion.glide(t0);
        motion.clear();
        let f = motion.frame(
            Some(Band {
                top: 5.0,
                height: 1.0,
            }),
            3,
            9,
            t0,
        );
        assert!(!f.gliding);
        assert_eq!(f.scroll, 3);
        assert_eq!(
            motion.wait(Duration::from_secs(1), t0),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn the_reveal_staggers_lines_and_caps_its_spread() {
        let t0 = Instant::now();
        let mut motion = PreviewMotion::default();
        motion.reveal(200, t0);
        let Some((_, step)) = motion.frame(None, 0, 0, t0).reveal else {
            panic!("a reveal is live");
        };
        assert!(step * 199 <= REVEAL_SPREAD);
        assert!(motion.wait(Duration::from_secs(1), t0) <= FRAME);

        let at = REVEAL_FADE / 2;
        assert!(reveal_fraction(at, step, 0) > reveal_fraction(at, step, 5));
        assert_eq!(reveal_fraction(Duration::ZERO, step, 3), 0.0);
        assert_eq!(reveal_fraction(REVEAL_FADE + step * 3, step, 3), 1.0);
    }

    #[test]
    fn fade_line_mixes_from_the_background_and_leaves_a_done_line_alone() {
        let line = Line::from(vec![
            Span::raw("plain"),
            Span::styled("red", Style::default().fg(theme::RED)),
        ]);
        let faded = fade_line(line.clone(), 0.0);
        assert!(faded.spans.iter().all(|s| s.style.fg == Some(theme::BASE)));
        let half = fade_line(line.clone(), 0.5);
        assert_eq!(
            half.spans[1].style.fg,
            Some(theme::mix(theme::BASE, theme::RED, 0.5))
        );
        assert_eq!(fade_line(line.clone(), 1.0), line);
    }

    #[test]
    fn the_band_glows_at_take_off_and_settles_on_landing() {
        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        paint_band(
            &mut buf,
            area,
            Band {
                top: 0.0,
                height: 1.0,
            },
            0,
            0.0,
        );
        assert_eq!(buf[(0, 0)].bg, theme::SURFACE2);
        paint_band(
            &mut buf,
            area,
            Band {
                top: 0.0,
                height: 1.0,
            },
            0,
            1.0,
        );
        assert_eq!(Some(buf[(0, 0)].bg), theme::selected().bg);
    }

    #[test]
    fn a_band_between_rows_lights_both_partly() {
        let area = Rect::new(0, 0, 4, 4);
        let mut buf = Buffer::empty(area);
        paint_band(
            &mut buf,
            area,
            Band {
                top: 1.5,
                height: 1.0,
            },
            0,
            1.0,
        );
        let bg = |y| buf[(0, y)].bg;
        let half = theme::mix(theme::BASE, theme::selected().bg.unwrap(), 0.5);
        assert_eq!((bg(1), bg(2)), (half, half));
        assert_eq!((bg(0), bg(3)), (Color::Reset, Color::Reset));
    }
}
