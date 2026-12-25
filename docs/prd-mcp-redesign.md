<!-- Created by Claude — Classification: INTERNAL -->
# PRD: MCP page, redesign

- Date: 2026-12-25
- Target: Muya 5 (`native/app`, Swift/AppKit). The request names Tauri; the page that ships today is the native one. `src/` is not touched.
- Extends: `docs/prd-mcp-layout.md`. App only: no daemon method, no config format and no permission rule changes.

## 1. Goal
Four tabs that a person can scan, filter and act on: tables instead of text, one details drawer, settings that are saved on purpose, and forms that need no JSON.

## 1.5 Intent Lock (closed 2026-12-25, by the operator's written request)

| Field | Locked value |
|---|---|
| Actor | The operator on the MCP page |
| Success | Servers, Inventory and Activity are filterable, sortable tables with a drawer on the right; Gateway is two columns with Reset, Test and Save; Add Server is Configuration then Review; Import takes several servers at once. Looks like the rest of Muya in dark and light |
| Failure | Something the old page could do cannot be reached; a security text is gone; a secret is shown or copied; a button does nothing; text overlaps or wraps word by word |
| Out of scope | Daemon methods, other pages, Muya 4 |
| Naming | Servers, Inventory, Activity, Gateway, Add Server, Import, Create with Agent, Test Connection, Move to Muya, Copy Configuration |

## 2. Non-goals
Invented health, made-up counts, literal secret values in a server definition, test data in the app.

## 3. What the daemon does not offer
The page leaves these out and never fakes them.

| Asked for | What exists | What the page does |
|---|---|---|
| Test Connection before a server is saved | `server_discover` works on a saved, enabled server | The drawer and the row menu have it; Review says that Muya connects when the server is added, and the result is shown afterwards |
| A test of a server that is running | `server_discover` returns at once and contacts nothing | The reply decides: with the status `running` the page says "Already running. It was not contacted again.", with the state the daemon reports; never "passed" |
| A test of a model that is not saved | `search_test` tests the saved model | Test Configuration is off while the model draft differs, with the tooltip "Save first" |
| Working directory, configuration scope | No field | Not shown |
| Last attempt, last success, last error | `status` and `lastCall` (the last successful call since the daemon started) | Diagnostics shows both under those names, plus the result of a test that was run while the page is open |
| Error text and payloads of a call | Argument types and lengths, response size, a short preview kept in memory | Shown as such; the result code is explained in words |
| Activity older than the newest 100 records | `audit_query` filters by server, tool, session and result before its limit of 100 | Result and session picks go to the daemon and so reach older calls; search, time and Errors only act on what is loaded, and the page says how many records that is |
| Exposed tool count per session | The fixed sentence about Compact | The sentence stays word for word |
| Environment values | Only names of Password Store entries | The form asks for the entry's name |
| Inventory arguments, environment names, tools | Not scanned | Compare says "Not reported"; servers Muya runs do have them |
| Severity and category of a scan warning | A code | Derived from the code in one tested table |
| Remediation of a scan warning | None | The explanation says what to check; no button |
| Health of Codex and OpenCode servers | None | Unknown |

## 5. Architecture
- `Resources/McpParts.swift`: glyphs (Lucide shapes on `GlyphIcon`), drawer frame, disclosure, callout, chip.
- `Resources/McpTable.swift`: one table for three tabs. `NSTableView` for reuse of rows, own header (sort, always visible), columns that give way by priority, keyboard, focus ring.
- Pure rules in `Resources/*Logic.swift`, unit-tested: filters, sorting, columns, counts, warnings, compare, activity, form, import plan.
- `ResourcesPage(scope: .mcp)` keeps the shared model and hands the Inventory tab to `McpInventoryView`. The Resources page is unchanged.
- `GatewayManager` stays the only owner of server data and actions.
- `ThemedSwitch`, `ThemedSegmented`, `ThemedSelect` and the buttons get keyboard focus only where a view asks for it, so other pages stay as they are.

## 6. Data model
No stored data changes. `McpRow` gains nothing that is persisted; filters, sorting and drafts live in memory.

## 9. Security
- Storing, moving or approving a definition needs the hash of what was previewed; later starts use the approved definition. Edit's save counts as storing.
- Typing, previewing and reviewing start nothing. These contact or start a server: Add, Save in Edit, Move, Approve, Test Connection and Discover, Test Tool, Log In. Refresh and the first visit ask Claude for the health of its own servers (as today).
- The daemon refuses values that are in the Password Store, and URLs with one of seven parameter names. Anything else can be in an argument or a URL. So arguments and URLs shown in the drawer, in Review and in Compare, and copied with Copy Configuration, pass one masking function: values of flags, variables and headers with a credential-like name (`--k v`, `--k=v`, `K=v`, `K: v`), every query value, the user part of an address, and parts that look like a key. It never drops or shortens an argument. A list of names cannot be complete: in doubt it hides too much, and Copy Configuration says "Check for credentials before sharing".
- Review always has Reveal, because a person must be able to see all of what they approve. When the command, the address or an argument is not shown in full, Review says so and Add, Save and Move stay off until Reveal was used. Each argument is one numbered line with control and direction characters written out, and the sandbox warning comes first. The edit form shows what is stored, as today.
- Compare looks for differences in the unmasked values and shows masked ones.
- Copying is always a click of its own.
- A failed call never changes the status of a server.
- A new server may not take the name of one in the list: `server_save` would replace it with its tools, login and approval. That includes a server that was moved back to its client, which the list does not show. Before Review and again before Add the page asks `tool_policies` for the name; only `not_found` means free.

These texts stay word for word and are looked for in the running app:

| Where | Text |
|---|---|
| Gateway, Tool visibility | the text of `GatewayCardLogic` about Compact and permission prompts; "Applies to sessions started after the change." |
| Gateway, search model | "Each model call uses your plan or API quota. It sends the query and candidate tool names and descriptions to the model provider." |
| Activity | "A failed call says nothing about whether the server is healthy." |
| Review of Add, Edit, Import | "This server can use the network."; "Sandbox disabled. This process can read and write files accessible to your account." |
| Move Back | today's question before it |
| Test Tool, Client Audit, waiting servers | their sheets and cards are not changed |
| Rows without a switch | a reason per kind |

## 10. Phases

### Phase 1: shared parts and Servers
Acceptance criteria: AC1, AC2, AC3, AC4, AC5, AC6, AC7, AC24, AC26
### Phase 2: Inventory
Acceptance criteria: AC8, AC9, AC10, AC11, AC25
### Phase 3: Activity and Gateway
Acceptance criteria: AC12, AC13, AC14, AC15, AC27
### Phase 4: Add Server and Import
Acceptance criteria: AC16, AC17, AC18, AC19
### Phase 5: Whole page
Acceptance criteria: AC20, AC21, AC22, AC23

## 11. Acceptance criteria
**AC-1:** The header holds Create with Agent, Import, Add Server and Close on all four tabs; the tabs have icons, Servers and Inventory show the number of rows without filters, Gateway shows the saved mode.

**AC-2:** The Servers table has Server, Workspace, Managed by, Connection, Status, Enabled and a menu; a click on a title sorts, a second click turns the order round.

**AC-3:** Search, Workspace, Managed by, Status, Connection and Enabled narrow the list together; a reload keeps them, the selection and the scroll position; an empty result says so and offers Clear Filters.

**AC-4:** Two servers of one name in two projects are two rows with different Workspace cells.

**AC-5:** A row without a switch shows a lock whose tooltip says why; an unknown state is never shown as disabled.

**AC-6:** The row menu and the drawer footer offer exactly the actions of the table in §11.1.

**AC-7:** The drawer is 380 to 480 points wide (560 while the Tools of a server that Muya runs are open beside the table), lies beside the table from 1050 points of page width and over it below, and has Overview, Configuration, Tools and Diagnostics; Escape closes it.

**AC-8:** The Inventory table has MCP Server, Workspace, Source, Endpoint / Command, Status and a menu, with search and filters for workspace, provider and scope; no text on the main screen names more than one folder and its parent.

**AC-9:** Chips show each tool with the version the scan found, the number of sources and of warnings; Sources groups by tool with missing ones closed and counted.

**AC-10:** Warnings are grouped, each with severity, component, one sentence, and a path that opens and can be copied.

**AC-11:** Compare puts two configurations side by side, marks rows that differ with a word as well as a colour, and Show differences only hides the others; no environment value appears.

**AC-12:** The Activity table has Time, Tool, Session, Via, Result, Duration; Duration is "—" when the record has none; search, result, session, time and Errors only work together; the 8 records of the test are exactly 8 rows.

**AC-13:** A click on a call opens its details with the result code explained, argument types and response preview in a JSON view that opens; Copy puts the facts of the call on the clipboard without the preview; Audit and Client Audit still open.

**AC-14:** Gateway is two columns from 980 points of page width and one below; no text block is narrower than 260 points at 1024.

**AC-15:** Changing a Gateway setting stores nothing until Save Changes. Stored values and draft are kept apart: a reload changes only the stored ones; an untouched field follows them; a touched field keeps the draft and says "Changed elsewhere to …". Save sends one `prefs.set` with only the changed keys. Reset returns to the stored values; Save is off without changes; the tab marks unsaved changes; leaving the page keeps the draft and quitting asks; a failed save says so and keeps the draft; Test Configuration is off while the model draft differs.

**AC-16:** Add Server has argument rows (or JSON), environment rows, path rows and fields for every way to log in, Advanced closed unless it holds something, and names each wrong field at the field, a duplicate environment name and a taken server name (also of a server that was moved back) included.

**AC-17:** Review lists name, transport, endpoint or command, arguments, Password Store entries, authentication and the permission texts; for each of the recorded definitions the new form sends what the form of 5.0.29 sent.

**AC-18:** Import has search, provider and connection filters, Select All Visible and the number selected. A name that Muya has, or that is already selected from another client or project, cannot be selected and says why.

**AC-19:** Review of an import shows each server with its own consent texts and its own checkbox, says that it leaves its client (naming the project) and is then available in every session through Muya. Servers go one after the other, each with its own hash. Results are Moved, Moved but not connected (offers Test Connection, not Retry), Failed, Not started. Retry sends the reviewed hash; `consent_required` brings the server back to Review; the first `vault_locked` stops the rest.

**AC-20:** `verify-mcp-redesign.sh` finds no overlap, no cut control and nothing outside the window on any tab at widths 1024, 1280, 1440, 1728, 1920 and 2560, dark and light; a width the screen does not allow is reported as not checked. Footers of drawer and forms are visible at a height of 640.

**AC-21:** Tab reaches every control of the page and of both forms with a visible ring; arrows, Return and Escape work in the tables.

**AC-22:** The texts of §9 are found in the running app by `verify-mcp-redesign.sh`.

**AC-23:** `verify-mcp-layout.sh`, `verify-mcp-tools.sh`, `verify-mcp-pending-approval.sh`, `verify-mcp-gateway.sh`, `verify-resources-inventory.sh` and `verify-laptop-layout.sh` end with no failure that the untouched tree at 43fff30 does not have. The progress file holds that list and every check that was changed on purpose.

**AC-24:** Diagnostics of a server lists its recent calls with the filter by original tool name, the alias a call was made by and denied decisions, and says when nothing is recorded.

**AC-25:** The drawer of an inventory item shows its fields, the text of its file where the old page did, and its state in every workspace.

**AC-26:** The Tools tab has search, and every tool opens to its description and argument schema.

**AC-27:** The model search has Custom model, Refresh and the texts for paused and unavailable.

### 11.1 Actions

| Server | Offered besides View Details |
|---|---|
| Built-in | none |
| Muya, waiting for approval | Copy Configuration |
| Muya, on | Edit, Test Connection, Disable, Log In (OAuth), Move Back (moved servers without OAuth), Copy Configuration, Remove (after a question) |
| Muya, off | Edit, Enable, Move Back (as above), Copy Configuration, Remove |
| Claude | Test Connection (asks Claude for the health of its servers, which may start them; "Claude did not report on this server" without an answer), Move to Muya |
| Codex, OpenCode | Enable or Disable (OpenCode: where the client reports a flag), Move to Muya |

Move to Muya can be refused when it is previewed; the server's row in the review then shows the daemon's sentence.

## 11.5 Protection list
Daemon and `muya-core` sources; the wire format of every `gateway.*`, `prefs.*` and `resources.*` call; `PendingApprovalsView` on Control; the Resources page; `ToolEditorSheet`, `ToolTestSheet`, `GatewayHooksSheet` behaviour.

## 12. Risk register

| Risk | Severity | Answer | Owner |
|---|---|---|---|
| A security text is lost while views move | High | AC22 | software-architect |
| Several consents fold into one click in Import | High | Review shows each server's own consent text; each has its own hash (AC19) | software-architect |
| Drafts hide what is really stored | Medium | Saved mode in the tab title, "Unsaved changes" beside Save | drafter |
| Live checks read the old views | Medium | Debug commands and scripts change with the views | qa-eval-developer |
| Hook records push gateway calls out of the newest 100 | Medium | `audit_tail` and `audit_query` are joined by time, session, via, tool and result; per key the larger number of records counts, query records first; calls from the tail alone show "—" for duration | drafter |

## 12.5 Failure modes
Daemon gone: the table says so and keeps the last rows. Password Store locked during Add or Import: the daemon's sentence is shown at the server it belongs to, the rest of an import is not started, Retry works after unlocking. Import stops in the middle: servers already moved stay moved and are listed; the rest stay with their client. A name held by a server that was moved back is not in the list: the daemon refuses it and the row shows its sentence.

## 13. Edge cases
Two projects with the same folder name: the parent folder is added. A selected row that a filter hides keeps its drawer. The window is narrowed while the drawer is open: it turns into an overlay. A definition with more environment entries than fit: the form scrolls, the footer does not.

## 15. Out of scope
New daemon methods for §3; the same table on other pages.

## 15.5 Decision log

| # | Decision | Rejected, and why |
|---|---|---|
| D1 | `NSTableView` with own cells and header | Stack of views: builds every row, slow from some hundred rows. `NSTableHeaderView`: cannot be drawn with the theme without replacing it. `NSCollectionView`: no rows for VoiceOver |
| D2 | One drawer per tab, beside or over the table | A sheet: hides the list. A split view: a divider nobody asked for, and state to store |
| D3 | One Save for the Gateway tab, one `prefs.set` with only the changed keys; the reply is the new stored state | Saving at once: contradicts the request. One call per setting: can store half of a draft |
| D4 | Import sends one server after the other | In parallel: the daemon holds a migration lock and writes one file per client |
| D5 | Keep the word "Unknown" in grey | Hiding the state: looks healthy |
| D6 | Add Server stays a sheet of 560 points | A drawer: would sit beside a table that can still be changed underneath |

## 16.5 Longevity

| Topic | Answer |
|---|---|
| Dependencies | None added; AppKit only |
| Schema | Unchanged. Unknown status, result and warning codes are shown as they come |
| Keys | None |
| Older daemon | Missing fields are optional; without an inventory the tab shows the plain list as before |
| Growth | 64 managed servers at most; the table reuses rows, inventory is capped by the scanner |
| Exit, handover | `verify-mcp-layout.sh`, `-tools`, `-pending-approval`, `verify-resources-inventory.sh`, `verify-laptop-layout.sh` |

## 16.7 Golden path
Open MCP, filter to one project, open a server, test its connection, close with Escape, add a server through Review, import two servers, change the reply format and save.

## 17. Open questions
None.

## 17.5 Assumption register

| # | Assumption | Why | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | `server_discover` is what "Test Connection" means: for a server that is not running it starts it, stores its tool list and reports "Started and listed N tools" | It contacts the server and calls no tool | The operator expects a test without starting the server | Low |
| AS2 | The state of a server per workspace may move from Compare to its drawer | Compare is asked for as two configurations | The operator misses the matrix | Low |
| AS3 | Client hook records belong in Activity | The request says gateway calls and events | The list gets noisy; Via filters it | Low |
