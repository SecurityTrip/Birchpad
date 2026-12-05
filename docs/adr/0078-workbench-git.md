# ADR 0078: Git in Workbench

A folder opened as a workspace can be a Git worktree. Read its status in the
background using the same Git program as the editor's Git margin. The tree
uses theme colors plus a named badge so the status is not communicated by
color alone. A changed descendant may mark a collapsed directory; deleted
paths are not added as fictional files. Non-repository folders stay unchanged.

The Commits tool opens in the left dock. It lists the Git worktrees of the
folders opened in the window, and separates working-tree changes and staged
changes. Stage and unstage are explicit per-file actions. A commit affects
only the index of the selected repository; it never stages the working tree
implicitly or pushes. The panel shows recent local commits; Git itself still
controls authorship, signing and hooks, and errors are reported in the panel.
