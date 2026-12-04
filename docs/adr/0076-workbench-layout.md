# ADR 0076: Workbench layout

## Decision

Group the editor and its split preview in a single framed surface. Give the left and right
docks and the bottom results and terminal their own framed surfaces. Use a short horizontal
tab rail with the active indicator along the edge beside the text. In Preferences, separate
navigation from the section's controls. Keep the existing menus, command bindings, splitters,
dock positions and native window decorations.

The layout is independent of color and typography. All surfaces use the active theme's
existing background, surface and border tokens. Birch and Forest add optional website-inspired
palettes over the existing light and dark themes; Default and Dark remain unchanged.
Appearance > Workbench layout returns to the classic edge-to-edge geometry without changing
the theme. Post-It and Distraction Free do not draw the Workbench frame.

Application-owned dialogs share one Workbench frame without changing their button semantics.
The floating Find window keeps its native title bar and groups the fields and actions;
actions move below the fields when the window is narrow. Operating-system file, print and
confirmation dialogs remain native. On Linux, GPUI's in-window confirmation fallback uses
Workbench colors when that layout is on. Classic keeps GPUI's original fallback.

## Why

Grouping related surfaces gives the workspace a clearer structure without adding translucent
layers, replacing operating-system dialogs, or requiring third-party theme files to add keys.
