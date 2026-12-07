# ADR 0079: Remember the main window and dock layout locally

Issue [#97](https://github.com/SecurityTrip/Birchpad/issues/97) exposed two different kinds of
state being lost on restart: native window placement and the user's arrangement of local panels.
Keep these values in `state.toml`, alongside the existing open-panel and workspace-root
preferences, not in exchangeable document sessions. Missing values keep the previous defaults.

- The regular main window records its last normal dimensions and native maximized state.
  Startup fits old bounds to a current display; command-line placement takes precedence.
  Minimize-to-tray and fullscreen are transient, not new startup states. The resize observer
  updates a snapshot in memory, and quitting flushes it without writing for every mouse move.
- Side docks keep the last divider widths in logical pixels; the editor takes the slack when
  the window changes size. A narrow window temporarily constrains both sides without saving
  the constrained widths as the user's preference. Only a divider drag saves a new width.
- Folder as Workspace records expanded directory paths per root. Restore walks those branches
  only; it leaves unrecorded branches closed and ignores paths that no longer exist. The
  no-session preference still governs panel persistence.

The Document Map drag solves a separate feedback problem: it anchors the gesture to the
grab point and the map's scroll scale at mouse-down, rather than recalculating the target
from a map origin that moves under the pointer.
