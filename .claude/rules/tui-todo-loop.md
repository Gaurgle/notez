---
paths:
  - "crates/notez-cli/src/tui/todo.rs"
---

# The board's wait loop

Loaded when Claude reads or edits `tui/todo.rs`.

- The wait loop in `event_loop` breaks as `Wake::Redraw` on an animation
  tick (yank flash, sync wave, preview motion) before it runs the
  file-change probe.
- In the pass that takes a finished sync, the probe must run before that
  break. The guard is `&& finished.is_none()` on the break condition.
- Without the guard, a synced pull reloads late, and the combined "vault
  synced; ... R to save and reload" message never shows.
- No test reaches this order: it lives inline in `event_loop`. When you
  add an animation or change the break, read the wait loop and keep the
  guard.
- The tree's loop is not affected. It ends its pass when it takes the
  finished sync, before any tick.

From NZ-88 (#117): the first diff put the wave's tick ahead of the probe
and every test passed; the reviewer found it by reading.
