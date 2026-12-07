# ADR 0080: Put the Document Map beside the active text editor

The Document Map used to occupy a whole right dock and displace the Function List.
Re-use the View menu toggle and the saved open-panel entry, but draw the map at the
right edge of the focused text pane, without dock chrome. Other right-hand panels
remain independent. Respect text-only modes and previews without an editor. The map
follows the focused pane in a split; the user's preferred width is in Appearance,
and small panes leave most of their space to the text.

The existing code miniature scrolls with the editor. Its drag uses the original
grab point even when the map itself scrolls. A read-only hover lens previews nearby
source lines without editing the document or scrolling the editor. The overview
stripe uses a separate, whole-document scale so its search, bookmark and diagnostic
marks stay in place as the miniature scrolls. Buckets limit the number of hit
targets on long files; among colliding diagnostics an error takes precedence.
The stripe does not scan for problems; it uses findings already supplied by a
configured language server. Git markers remain separate.
