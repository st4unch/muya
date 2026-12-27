# Mini-PRD: documents open beside the work (Muya 5.0.32)

## 1. Goal
A document is one click away and does not hide what the user is doing. Asked by the operator on 2026-12-27.

## 2. What changes
1. The rail has no Queue item. The push / merge queue stays as a tab of the Kanban page.
2. A click on a Kanban card opens its document; dragging a card still moves it.
3. A document opens on the right, beside the terminal or the board, in a pane with a movable divider.
4. A plain click on a file path in a terminal opens it, also while the program in the terminal tracks the mouse.
5. Images and PDF files open the same way (the viewer already shows them).

## 3. Decisions
| Question | Decision | Why |
|---|---|---|
| Which document does a card open? | `docs/prd-<slug>.md`, else its progress file | The PRD is the document; some cards have only the progress file |
| Files screen | Unchanged: the file fills the middle | The tree is already beside it |
| Too narrow for two panes | The document covers the content, as before | A terminal squeezed to a few columns is unreadable |
| Click on a folder path | Still the menu | A folder has no single obvious action |
| Program tracks the mouse | A click on an existing path is Muya's; a drag that starts there is passed to the program; with Option held everything goes to the program | Claude Code tracks the mouse, so the old rule asked for Shift every time |
| Keyboard focus | Stays in the terminal or on the board | The user goes on typing |

## 4. Do not change
Right-click menus, text selection, Shift and Command clicks, unsaved-changes questions, the Files screen, the inspector's saved width.

## 5. Integration
`Frame.swift` RailItem · `ScreenRoute.swift` · `FrameWiring.swift` refreshFrame / showFiles · `UI.swift` openViewer / hideViewer and the split ·
`Viewers.swift` ViewerPane (image, PDF, Markdown, text) · `TerminalView.swift` mouse and links · `QueueViews.swift` KanbanView.

## 6. Acceptance
1. `rail Queue` does not exist; the Kanban page shows Queue, Branches and Kanban tabs, and the rail marks Kanban on all three.
2. A click on a card opens its document beside the board; a drag moves the card and opens nothing.
3. On Control the viewer's left edge is right of the terminal's right edge, and the terminal is at least 320 pt wide.
4. A plain click on a file path opens it with mouse tracking off and on; with tracking on the program receives nothing of that click.
5. A drag from a path with tracking on reaches the program, press included.
6. A PNG and a PDF path open as an image and as a PDF.
7. Closing the document gives the terminal its width back.

## 7. Out of scope
Paths without a slash (`README.md`), `file:42`, paths wrapped over two lines, several documents side by side.
