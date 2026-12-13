# GUI accessibility notes (spec §14, card C6 step 4)

`vtrex gui` is the egui/eframe management surface. This page records
what its accessibility story is and is not — the spec's §14 risk row
("egui a11y (weak screen-reader support)") accepted the limitation for
a local single-operator tool; this is the "noted in docs" half of that
mitigation.

## What works today

- **Full keyboard reachability for every control.** egui gives immediate-mode
  widgets first-class keyboard navigation out of the box: `Tab` cycles focus
  through the controls in order, `Space`/`Enter` activates the focused
  button, and text fields accept typing, arrow keys, and the standard editing
  keys. The GUI's controls — base URL field, model name field, API key
  (password) field, **Save model endpoint**, **Open docs** — are all reachable
  this way. No custom key handling was added (card: do not over-invest).
- **Window-level keyboard/WM behavior.** Move, resize, minimize, and close go
  through the window manager (winit), so the usual WM shortcuts and
  accessibility hooks (e.g. compositor zoom, WM focus-follows-mouse) apply
  unchanged.
- **Focus is visible.** egui draws a focus outline on the focused control, so
  keyboard users can see where they are.

## What egui does NOT give (the §14 note, verbatim scope)

- **Screen-reader support is weak.** egui renders to a GL canvas, not to a
  native widget tree. The `accesskit` feature (enabled in this build) exposes
  an accessibility tree to AT-SPI on Linux and the platform APIs on
  Windows/macOS, but the exposed structure is coarse and screen-reader
  behavior is best-effort at best. Do not plan on Narrator/orca driving this
  window faithfully.
- **No braille-display or refreshable-braille integration.**
- **Limited theming/contrast tooling.** Colors come from egui's visuals; a
  high-contrast theme is a later card's job, not something the current build
  exposes.
- **Immediate-mode semantics.** There is no persistent widget tree, so
  screen-reader "object persistence" across frames is not a thing egui
  offers.

## Position (spec §14, unchanged)

Acceptable for a local single-operator homelab tool. The management
journey is fully operable from the keyboard, and the CLI/TUI surfaces
remain the headless-first-class path for anyone who needs a more
assistive-technology-friendly interface. Revisit only if accessibility
becomes a requirement (spec §14's stated trigger).