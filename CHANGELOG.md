# Changelog

All notable changes to Muya are documented here, newest first.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [5.0.35] - 2026-12-31

### Added

- **Labs: see how a long command gets on.** While an agent's command runs in a lab, you see its job number, how much the lab downloaded and
  how fast, and whether it is trying again. A slow download and a stuck one now look different. The command and its output stay when the
  call that began it ends early.
- **Labs: commands in the background.** An agent gets the job number at once and is told when the command ended. It can list and stop its commands.
- **Labs: what is in a lab.** An agent can ask for the free disk space, installed programs, Docker images and running commands.
- **Labs: two copies of one project.** A second copy gets its own name, and an agent no longer replaces a copy without saying so.
- **Labs: small files without a detour.** An agent can write a small text file straight into a lab.
- **See that the Password Store is locked, and unlock it, on the Control page.** A notice with an Unlock button stands at the bottom while it is locked.
- **An agent can ask to let its MCP server read a folder.** The request card shows each folder, and nothing is readable before you approve.
- **One step of a crew's run can be read in full.** The run itself now shows the newest report and one line for each other step.
- **Hooks show what they run.** The Hooks list and agents see the matcher and the script, never its arguments.

### Fixed

- **The Password Store locked itself while the Mac was in use.** It now stays open until the Mac's screen is locked and nobody has used it for 15 minutes.
  A long sleep and the Lock button lock it too.
- **Touch ID could not be turned on.** macOS refused the way it was stored. The key now lives in the Mac's security chip. The button shows only on a
  Mac where a fingerprint is set up.
- **An MCP server that cannot read its own script now says so** and names the folder, instead of advising to turn the sandbox off.
- **An MCP server without credentials can be added while the Password Store is locked.** Muya checks it for pasted secrets before its first start.
- **Deleting a lab warned about changes that were already on the Mac.**
- **A model provider's "too many requests" error now says when your credit or quota is used up,** and shows the provider's own explanation.
- **Open tabs get the "Update" mark when Muya's tools come or go,** also when the program itself did not change.
- **Lab tools were missing in sessions opened before the Labs key.** They appear now without a restart, and a closed tool says why.
- **Programs installed in a lab were not found by agents** when their installer changed only the console's settings.
- **`pkill -f` in a lab could end the agent's own command.**

## [5.0.34] - 2026-12-29

5.0.33 was given out as a trial only. Its changes are listed here too.

### Added

- **One card for every request of an agent.** When an agent wants to add an MCP server or needs a tool, the card shows on every page with what
  is asked, by whom and what it would get. You approve or reject it there, in the server's row or from the notification, and the session that
  asked is told.
- **"Approve and always allow".** You can let one agent session add servers of the same kind without asking again. The rules are listed on the
  MCP page, and you can remove them there.
- **An agent waits for a locked Password Store.** It says what it waits for, and goes on by itself once you unlock it.
- **An agent can ask for a tool it was not given,** and goes on after your answer.
- **Tools that new agents get.** Under Agents > Configuration you choose whether they get MCP servers and skills. Nothing is given until you choose.
- **Search inside an MCP server that is itself a gateway.** Switch it on per server; a question then took two calls instead of four in our trial.
  You can allow, ask for or switch off single tools behind it.
- **Labs: Linux machines for projects that should not run on your Mac.** A lab sees none of your files, passwords or sign-ins, and stops by itself
  when nobody uses it. You choose which addresses it may reach, and the page lists what it tried and was refused. Labs needs a key, which you
  enter on the Labs page.
- **A marketplace on the Labs page.** Debian 13 with Claude Code, Docker and git; Parrot OS; and HexStrike AI, whose security tools Claude, Codex
  and OpenCode can call. A project is ready only after Muya has tried one of its tools.
- **Copy a project into a lab and choose which changes come back.** Files that you take back replace yours only after a copy of the old ones is kept.
- **A lab is a workspace.** Its terminals and its files show in Muya like those of a folder.
- **Say "install HexStrike" and it goes into a lab.** With a Labs key, Claude, Codex and OpenCode are told to put security tools, servers and
  unknown code into a lab. Say "on this Mac" and it goes there. Everyday programs stay on the Mac.
- **Agents can do on the Labs page what you can,** except entering or removing the key.
- **A tool of another MCP server may take longer than a minute.** Muya used to end it after 60 seconds. Now the agent gets an id after 50 seconds
  and collects the result when it is done, up to 30 minutes later.

### Changed

- **An approval of a server that uses the Password Store is kept in the Password Store.** While the store is locked, such a server can be switched
  off, but not changed or removed.

### Fixed

- **A crew no longer counts a check that could not be run as a failure of the work.**
- **The last line of a wrapped text is no longer cut off** on some pages.
- **The list of third-party licences in the app is complete again.**
- **This version recognises the terminal service of 5.0.32 and 5.0.33.** It needs this to keep your open terminals running through the update.

## [5.0.32] - 2026-12-27

### Added

- **Documents open beside the terminal and the board with one click.** This now also works for images and PDF files.
- **A card on the board opens its plan.** Queue has no place of its own in the menu any more; it belongs to the Kanban page.
- **Muya registers its tools with Claude Code, Codex and OpenCode by itself,** also with one that you install later.
- **Tab and Shift-Tab work everywhere:** in dialogs, on pages and in open menus. A ring shows where you are.

### Fixed

- **The word that a crew or a background agent stopped could wait for hours** when unsent text was left in the prompt box of the session that
  started it. In Claude Code, Muya now waits until you have not typed for two minutes, puts the text aside with Claude's own Ctrl+S, sends the
  message, and your text comes back as it was. In Codex and OpenCode the message still waits for an empty box.
- **A question of a crew no longer goes quiet.** If nobody answers, its session is told again, up to three times, an hour apart. You are
  reminded every two hours while a message cannot be delivered, and the details of a run on the Agents page say why.
- **An agent that adds a model provider gets the right directions.** Where you approve providers, it is told to name the models, because Muya
  does not contact the server first. When it named a Password Store entry, it is told that you only confirm that entry.
- **The list of models no longer says that Pi cannot be used** while one of your own model providers is ready.
- **This version recognises the terminal service of 5.0.31.** It needs this to keep your open terminals running through the update.

## [5.0.31] - 2026-12-27

### Added

- **A tab you rename in Muya gives its Claude session the same name.** Muya types Claude's own `/rename` into the tab once Claude is at rest,
  its input box is empty and you are not typing there. Where another running session already has the name, Claude adds a word to it and the
  tab keeps the name you chose. This is for Claude Code only, not Codex or OpenCode.

### Fixed

- **A terminal could fail to open while other programs opened terminals at the same moment,** with "No such file or directory" or "os error
  -6". Muya now tries again, and reads the terminal's name in a way that does not fail then.
- **After a Muya update open tabs were marked "Update" although Muya's tools had not changed.** An update that brings the same tools no longer
  marks them.
- **A deleted Password Store entry could come back** when an older Muya that was still running saved the store. Muya now notes which entries
  you delete and leaves them out.
- **This version recognises the terminal service of 5.0.29 and 5.0.30.** It needs this to keep your open terminals running through the update.

## [5.0.30] - 2026-12-26

### Changed

- **A new MCP page.** Servers, Inventory and Activity are tables you can search, filter and sort; the row you pick opens beside the list with
  its configuration, tools and diagnostics. Gateway has its settings in two columns with Reset, Test and Save. Adding or importing a server
  ends with a review of what will be written and what the server may reach.

### Fixed

- **"Update ready" stayed at the bottom of the window after an update** and offered the version that was already running.
- **In a low window the settings button lay over the last pages of the left bar.** The pages now move closer together and show only their
  icons when there is no room for the names.

### Security

- **What a background agent starts stays the agent's** also when it runs in a terminal of its own, such as tmux, behind a login, or below very
  many other programs. Such a program could use Muya's tools as if you had started it.
- **A program that outlives its agent gets no tools any more,** neither when the agent is opened again with others nor after Muya's background
  service was restarted, as in an update.

## [5.0.29] - 2026-12-26

### Added

- **Agents can add a model provider on their own.** An agent in a Claude Code, Codex or OpenCode tab, a background agent or a crew names the
  address, the model and an entry of the Password Store. Muya tests the model first and tells you what was added. The agent never sees the key.
  You decide in Agents → Configuration whether they do it on their own or ask you each time.
- **Give a background agent or a crew the entries it needs.** It can use these entries of the Password Store and no others, also after the
  store has locked itself, for up to a day. Lock ends that at once. A crew hands them on to its agents.
- **Pi installs on a Mac without Node.js.** Muya finds a Node.js you already have, also one of nvm, fnm, Volta, asdf or mise, and otherwise
  brings its own copy when you click Install.

### Changed

- **A new Agents page.** Crews and ready-made agents are cards you start with one click. Below them are Running and History with a search; the
  run you pick shows its answer, questions, folder and token usage beside the list. Run again fills in the form with the same settings.
- **Save and Approve test a provider first.** What does not pass is not saved as ready; you can still save it switched off.
- **An agent that was given single entries is held to them everywhere,** for SSH servers and operations too.
- **An agent's search of past conversations stays in its own folder** unless it asks for more, and stored passwords are masked in what it
  reads. While the Password Store is locked it cannot search other folders.
- **What an older Muya writes to the Password Store no longer sets a changed password back,** and entries that were put back are named.

### Fixed

- **The Resources page** could show an empty page with its buttons spread over it.
- **"Copy from Password Store" in the provider form** did nothing when it was clicked.
- **Muya fits a 14-inch display.** A window from a larger display is brought fully onto the smaller one, and dialogs are no longer higher than their window.
- **Terminals no longer repeat or break lines** after the window, a panel or a tab changed their size.
- **Terminals no longer show pieces of colour codes or leftover rows** after you covered the window or switched tabs while an agent was
  writing. Muya copied the screen in the middle of a code; full-screen programs such as Claude never corrected it.
- **A search on the Agents page that finds nothing** says so instead of leaving an empty list, and Run again keeps single tools.
- **Installing the Muya plugin** uses the newest Claude on your Mac when an older one is installed too.
- **A tab you renamed in Muya follows Claude again.** The name given last counts: a later `/rename`, or a new name on the Sessions page, reaches the open tab.
- **A session restart is no longer lost** when something looked at it at the same moment.
- **A note deleted while it was being synced** no longer comes back.
- **The Sessions page applies its filters to the whole search,** and says which conversations it could not read.

### Good to know

- Model providers and entries handed to agents are not known to Muya 5.0.27 and older. Do not go back to one of these after you set them up.
  Muya 5.0.28 can use the providers, but forgets which agent added them.

## [5.0.28] - 2026-12-25

### Added

- **Your own model providers for background agents.** Agents → Configuration takes any OpenAI-compatible address with its key.
  Test it there, choose its models, and Pi agents can run on them. The key stays in the password store: an agent never gets to see it.
- **Take over providers you already use.** Muya finds them in the settings of Claude Code, Codex and OpenCode and shows what it would copy before it does.
- **An agent can propose a provider,** and only you can accept it. It cannot turn one on or change an address by itself.
- **The session that started a background agent hears when it is over.** Claude, Codex and OpenCode get one line in their tab when the agent has
  finished, failed or needs you. It is never typed over something you are writing, or into a question on the screen: it waits until the line is free.
- **Change the master password** of the password store: SSH → Password Store → More → Change master password. All entries stay. Backups and
  other copies of the store still open with the old password.
- **Agents ask Muya which models exist** instead of guessing a name that may be out of date.
- **Search what was said in Claude, Codex and OpenCode sessions.** The search of the Sessions page reads the conversations of all three. All your words must occur,
  in any order; "in quotes" is an exact phrase; "calisti" also finds "çalıştı". The best session comes first and its card shows
  where the words are and who said them. View opens the conversation at that place, and Next goes to the next hit.
- **OpenCode conversations can be read in Muya,** and old Codex and OpenCode sessions that are no longer listed can be found.
- **Agents can search past conversations too,** with the new tools search_history and read_history.

### Changed

- **Short cards on the Agents page.** A card shows what the agent does and its state, no longer its whole output. The session that gave the work reads that.
- **A model that is refused is a clear error:** the agent shows as failed and names the models that work, instead of standing idle.
- **Update all open sessions at once.** When Claude, Codex or OpenCode has a new version, one line above the agents list says how many
  sessions can move to it. "Update all" asks once and restarts them a few at a time. With "When idle", each Claude session waits until it has nothing to do.
  You can put the line away until the next version.
- **SSH passwords go only to the server they belong to.** A jump host that asks for a password needs a key now, also when it has the same
  password as the server behind it.
- **The update sign on a session is a small icon now,** so the session's name and folder are readable again.

### Fixed

- **Two copies of Muya that save to the password store** no longer overwrite each other's new entries. What an older copy still leaves out is put back.
- **The model, context and cost fields at the bottom went empty after a Muya update.** Sessions that stayed open during the update had
  no data any more, although the fields were chosen. They now keep it, and sessions this happened to get it back.
- **OpenCode sessions never showed that a new version was installed.**
- **A session whose old program file was already deleted by the update** is recognized too.

## [5.0.27] - 2026-12-24

### Added

- **Crews: teams of background agents that finish a job by themselves.** Give a crew a goal and a folder on the Agents page.
  Muya keeps a todo, lets members that do not need each other work at the same time, and runs items that name the same files one after another.
  An item is done only with evidence, a check at the end sends back what is not right, and after a set number of tries
  the run stops and asks you. If your plan runs out, the crew waits and goes on later. Your Mac does not go to sleep by itself while a crew works.
- **Three crews are ready:** Developer (plan, code, review, test), Daily jobs (plan, do, check) and Video (brief, script,
  pictures, titles, check).
- **Describe a crew in your own words** under "New crew", and Claude writes it. Or ask Claude, Codex or OpenCode in a
  terminal: "make me a crew that ...". Each of them can also start a crew, or only some of its steps, and read the result.
- **Claude, Codex and OpenCode know about Muya's agents by themselves.** Ask for work in the background or by a team, and they can
  hand it to Muya with one new tool, `muya_agent`, instead of only using their own subagents. Muya also gives them its guides, so no plugin is needed.
- **Open sessions can move to the new version.** Muya keeps sessions running for days, so Claude, Codex or OpenCode could stay old after they
  updated themselves. Such a tab now shows "Update": one click restarts its agent in the same tab, with the same conversation. For Claude you can
  also choose "When idle". Nothing restarts by itself, and Muya asks first.
- **Claude is told when the work is over.** A Claude session that Muya started can go on with something else and gets a message
  when its background agent or crew has finished or needs an answer.

### Changed

- **The compact tool list no longer shows `bridge_send`,** which only helps with a second Mac. Agents still find it with search,
  and still answer messages from another Mac.

### Fixed

- **Codex tabs could not use Muya's tools** (crews, messages to other sessions, the vault) with newer Codex versions: "needs a
  verified Muya session". Muya now starts Codex so that it stays in its own tab. Reopen Codex tabs that are already open.
- **An old Claude could be started after a restart of your Mac.** If more than one Claude is installed, Muya now uses the newest one that works
  everywhere: for restored tabs, for new ones and for "Create with Claude". It also finds a Claude, Codex or OpenCode that is set up only in `.zshrc`.
- **Resume on the Sessions page** now starts Codex and OpenCode with your permission setting, like everywhere else in Muya.

## [5.0.26] - 2026-12-24

### Added

- **Background agents.** The new Agents page runs agents without a terminal. Start one yourself, or let an agent you
  work with hand it a task. You can message it while it works, stop it, close it and reopen it with its conversation.
  It works without asking you: Claude with its permission checks bypassed, Pi in a sandbox where commands
  write only in its folder and have no network, or without one if you choose that. When a command needs to leave the
  sandbox, Pi asks. Questions appear on the Control page, and "Auto-allow permission prompts" answers them too.
  Each agent shows which session started it, its task and the tokens it used.
  They start with only file and shell tools, so they use far fewer tokens than a full Claude session.
- **Choose Claude or Pi for a background agent.** Claude uses your Claude Code sign-in; if Claude
  Code is missing, too old or signed out, a button on the Agents page takes care of it in a terminal tab. Pi runs OpenAI
  models with your ChatGPT plan: install it and sign in once on the Agents page. Pi needs Node.js 22.19 or newer. Your
  Codex sign-in is not touched.
- **Four ready-made agents: Planner, Worker, Verifier, Recheck.** Start one from the Agents page, or let an agent pick one
  by its role. Each works on Claude or on Pi: by default Muya takes the one that is ready and has plan left, and says so
  when it had to switch. Planner and Recheck cannot change your files. You can change the engine, model and instructions
  of each, and go back to the default. The page counts how often each was used.
- **Background agents can use Muya's tools.** SSH servers, the Password Store, connected MCP servers, skills, sessions,
  schedules and more. Pick them when you start an agent, or let the agent that started it attach them later when they turn
  out to be needed. An agent has only what was attached to it, never sees the value of a secret, and Planner and Recheck
  get only tools that read.
- **Agents can find and load your installed skills through Muya**, also skills that were installed for another CLI. Apps that
  support the new MCP Skills extension get the list from Muya directly.
- **What is left of your plans.** The Agents page shows how much of the 5-hour and weekly limits is used and when they
  reset, and warns you before you start an agent on a plan that is almost used up. The ChatGPT numbers need the Codex
  CLI, signed in.

### Changed

- **Less work in the background.** Muya no longer refreshes its status, session and folder lists while its window is hidden, and
  no longer reads an unchanged conversation again. Its background programs are smaller.

### Fixed

- **The vault stays open while you use your Mac.** It locked after 15 minutes without a touch on Muya itself, even when
  you were working in another app. It now locks after 15 minutes in which nobody used the Mac.

## [5.0.25] - 2026-12-23

### Added

- **Notes sync between two Macs.** Two Macs running Muya keep the same notes vault (notes and attachments) in step,
  directly with each other and without a server. Add a paired device to the sync group, then choose Realtime, every
  few minutes, or Manual; "Sync now" works in every mode. Edits made on both sides are kept as copies instead of being
  overwritten, and a large delete coming from the other Mac waits until you review it. Finding the other Mac on the
  local network is off until you turn it on. Contributed by Furkan Sayım.

### Fixed

- **Agents' Muya tool calls no longer wait for each other.** A long `run_with_secrets` or `ssh_run` held up every
  other Muya call from the same agent until it finished. Up to eight calls now run at the same time.

- **After a restart of your Mac, every tab comes back with the conversation it was showing.** Some came back as an empty
  shell or with an older conversation. Muya now also records which conversation a Codex tab runs, follows you when you
  change the conversation inside a tab, and recognises a Claude, Codex or opencode you started by typing its name. If it
  cannot tell for sure which Codex conversation belongs to a tab, the tab opens as a shell instead of guessing.
- **An agent that starts and then waits quietly is recognised.** Its tab could stay marked as a plain terminal.
- **The menu bar icon is there again after an update.** The new copy now creates its icon once it has taken over from the old one, instead of during the few seconds when both were running, and gives it a fixed name so macOS keeps its place.
- **Sandboxed MCP servers started with uvx, npx or bunx work again.** They failed with "Could not create temporary file ... Operation not permitted". Muya now gives each of these tools its own private folder for downloads and caches, so nothing the sandbox runs can change the tools you use yourself. The error message also now says to turn the sandbox off for the server when it needs to write elsewhere (Sandbox paths are read-only).

## [5.0.24] - 2026-12-17

### Changed

- **A better Sessions page.** Past Codex and opencode sessions are listed next to Claude's, each with its agent
  badge. Filter by agent and by date, group the list by project, pin sessions to the top, and rename a Claude session
  (Claude Code shows the same name). Keys: ⌘F search, ↑/↓, Enter resumes, Space previews, ⌘R renames, ⌫ archives
  (with Undo), Esc clears. The preview follows the selection and highlights the search term. Right-click a row to
  reveal it in Finder or copy its path or resume command. Content search is faster and also covers running sessions.

- **A redesigned MCP page.** Servers, Inventory, Activity and Gateway tabs, with a server list on the left and the
  selected server's details on the right.

### Added

- **A Tools editor for each MCP server.** Rename a tool, rewrite the description the model sees, turn a tool off,
  require your approval for every call, set default values for its parameters, and test it from Muya. The changes
  apply to every call that goes through Muya.

### Fixed

- **Local MCP servers started with uv, npx or bun work in the sandbox.** Their package caches and installed runtimes are now reachable (read-only except the cache), while credential folders stay blocked, and when a server fails to start, Muya now shows the last lines it printed.
- **opencode tabs started from the New agent window right after Muya opens** also get their own server.
- **Sessions page:** the `branch=` filter now works for past sessions; resuming a session whose folder was deleted
  asks first instead of silently starting in your home folder; a session with no known folder says so; dates older
  than a week show as a date; closed Codex conversations are no longer listed as running; the page no longer starts
  a `claude` process every 10 seconds while it is open.

## [5.0.23] - 2026-12-17

### Changed

- **A tighter Schedules page.** Each schedule is now one row instead of a big card, with its on/off switch, status, when it runs, last and next run, run count and the Run now, History, Edit and Delete buttons in a line. Running schedules come first, the stat tiles are one summary line, the "Run when Muya is closed" box is a thin strip, and narrow windows hide the less important columns instead of clipping.

### Fixed

- **File and folder links work again in Claude tabs.** When the program in a tab uses the mouse (Claude Code's fullscreen mode does), hold ⌘ and click a path to open it. Hover with ⌘ held to see the underline.
- **opencode tabs opened by an agent or restored after restart now use their own server**, so Muya tools that need a verified session work there too. The first opencode tab after Muya starts gets it as well, and a refused tool call now says how to fix it.

## [5.0.22] - 2026-12-16

### Added

- **Agents can see your terminal tabs.** The new Muya tool `list_terminals` lists every terminal tab open in Muya:
  its number, name, what runs in it (shell, Claude, Codex or opencode), its folder, whether it is waiting on a
  prompt, and which tab the agent itself runs in. An agent can then type into the right tab with `send_terminal` or
  read it with `read_session`. Before, a tab where opencode or Codex was started by hand could not be found:
  `list_sessions` shows Claude sessions only.

## [5.0.21] - 2026-12-15

### Fixed

- **MCP servers on your company network work through Muya.** A remote MCP server whose address is on an internal
  network (for example 10.x or 192.168.x, or a company name that resolves there) got no tools: the gateway refused
  every address that was not on the public internet. Internal and local addresses are now allowed, for servers you
  add and for servers an agent adds. Cloud metadata, link-local and other reserved addresses stay blocked, and the
  address is checked again on every connection.
- **The real reason when a server is refused.** A client that runs an MCP server through Muya (after "Move to Muya")
  showed only "Muya's client relay is unavailable". It now shows why, for example that the address is blocked by the
  gateway's network policy.
- **opencode 2.x tabs can use your stored keys again.** opencode 2.x hands its work to a shared background service,
  so Muya could not tell that the request came from its own tab and refused `http_request` and `run_with_secrets`
  ("needs a verified Muya session"). Muya now starts opencode with its own private server inside the tab
  (`--standalone`) when the installed opencode supports it, and its opencode session list uses the same, so it keeps
  working when the background service is stuck. Older opencode gets the same command as before. Tabs that were already
  open keep the old behaviour: open them again.

### Changed

- **Approve an agent's MCP server without opening the MCP page.** When an agent adds or changes a server, a card
  appears at the bottom of the Control page and at the top of the MCP page, with Approve and Reject. It shows where
  the server connects and whether that address is on the internet, your internal network or this Mac itself (in red:
  an agent could be listening there), which stored key it wants, and which agent asked. Approve or Reject on either
  page and the card goes away on both. The notice now points to these cards.

## [5.0.20] - 2026-12-15

### Added

- **Your agents can connect an MCP server for you.** Ask Claude Code, Codex or opencode to "connect Tavily" and it can
  now add the server to Muya's MCP gateway itself, edit it later, list what is there and remove what it added.
  - **Keys stay in your Password Store.** The agent never types or sees a key: it names a secret you already stored
    and says how to send it (as a bearer token, a header or a URL parameter such as `tavilyApiKey`). If the secret is
    not there yet, the agent asks you to add it.
  - **Same safety as when you add a server.** A local server runs in the sandbox, and an agent cannot turn it off or
    widen it. Remote addresses follow the same rules as in Settings.
  - **You approve first.** A server an agent adds does nothing until you approve it in Settings > MCP: nothing connects
    or starts, no key is sent and none of its tools is offered. The row shows where it connects or what it runs, which
    stored key it wants and how it is sent, and "Added by agent"; Approve or Reject with one click. If an agent changes
    the address, command or key later, the server waits for your approval again. An agent cannot point a server at an
    address on your own machine or network.
  - **You stay in charge.** Muya shows a notice for every server an agent adds, changes or removes, and writes it to the
    audit with the agent's session. An agent can only change or remove servers an agent added, sees yours by name
    only, and cannot turn a waiting server on. Editing a server yourself makes it yours.

- **Choose TOON or JSON in Settings › MCP.** JSON restores the previous tool replies, including structured data.
  The setting takes effect on the next call. Agents can change it with `set_reply_format`.
  `MUYA_MCP_TEXT_FORMAT` overrides the setting for an individual MCP server process.

### Fixed

- **Compact Muya tool replies now reach the model.** Schema-less tools send the full result as text, so Claude Code,
  Codex and OpenCode can read the smaller tables. Session lists include the terminal kind, who is calling, and any
  permission prompt a session is waiting on. Schedule tables include the timing and run details.
- **Auto-approve works again with Claude Code 2.1.347.** Claude Code now writes its permission prompt footer in lower case
  ("esc to cancel"), and Muya stopped recognising the prompt: auto-approve never fired and sessions never showed as
  waiting. Both the old and the new prompt are recognised.
- **"Move to Muya" works for servers whose key is in the address** (for example Tavily's `?tavilyApiKey=`). The key moves
  into your Password Store, the saved address no longer contains it, and it is added back only on the outgoing request.
  "Move Back" restores the original address and removes the stored copy, so moving it in again with a new key works.

## [5.0.19] - 2026-12-15

### Added

- **Muya can be the one place your agents get their MCP servers from.** A new MCP page in Settings lets you add an MCP
  server once and give it to Claude Code, Codex and opencode through Muya:
  - **Local servers** (a command Muya starts) run in a sandbox. **Remote servers** (an https address) connect with
    pinned DNS and no redirects; the ones that need a sign-in use OAuth, and the tokens stay in Muya's vault.
  - **Turn a server off** without deleting it.
  - **Audit.** Every tool call that goes through Muya is logged with the agent, the server, the tool and the result,
    with secrets hidden, and the page filters that log.
  - **Move servers into Muya** that an agent already had in its own config, and move them back if you change your mind.
  - **Optional model-assisted tool search** (off by default) helps an agent find the right tool among many.
- **Shorter MCP tool replies.** Muya's MCP tools now answer agents in a compact text form (tables for lists), about a third
  fewer tokens across the common calls. The structured JSON part of each reply is unchanged. Set
  `MUYA_MCP_TEXT_FORMAT=json` to get the old text back.

### Fixed

- **Clicking the arrow of a collapsed session header no longer opens the session menu.** An invisible More button sat on top
  of the arrow; it is now hidden while the header is collapsed or in grid mode.

## [5.0.18] - 2026-12-14

### Added

- **opencode now works like Claude Code and Codex.** Everything you can do with the other two agents is wired up for opencode:
  - **Permission modes.** New agent offers the same permission modes for opencode; the fresh-install default is Bypass.
  - **Worktree from the Branch field.** Fill in Branch in New agent and Muya makes and owns a worktree for the opencode session, like it does for Claude.
  - **Reopen after a restart.** Open opencode tabs come back after Muya restarts or updates, in the same conversation.
  - **Schedules.** A scheduled prompt can run opencode (`opencode run`, with its JSON output read back into the run history).
  - **Resources.** Install skills and MCP servers for opencode from Resources, and create new ones with opencode.
  - **Live status.** The agent card shows Working and waiting-for-permission live, as it does for Claude and Codex.
- **Clearer MCP errors when a terminal tab is addressed as a session.** If an agent calls `read_session`, `send_to_session`,
  `close_session`, `compact_session` or `usage` with the name of a plain terminal tab, the error now says it is a terminal tab and
  which tools to use for it, instead of "no running session matches".

### Fixed

- **opencode is found the way your shell finds it.** Muya looks in the PATH it was started with first, so an opencode installed
  in an unusual place is found. A TUI started by its absolute path is recognised, and its conversation stays attached.
- **A fresh opencode install is not reported as broken.** An empty session list (a new HOME prints nothing) now counts as a working opencode.
- **Secret tools work from opencode and Codex tabs.** `run_with_secrets`, `http_request` and secret placeholders in typed text
  were refused inside an opencode or Codex tab Muya opened ("not running under a Claude session"). They now accept any caller
  that runs inside a Muya-launched Claude, Codex or opencode tab; plain shell tabs and outside programs are still refused.
- **opencode 2.x permission modes.** opencode 2.x ignores `OPENCODE_PERMISSION`; Muya now passes the mode through
  `OPENCODE_CONFIG_CONTENT` as well. For opencode tabs Muya opens, this replaces a value you set there yourself.
- **`read_session` reads Codex and opencode tabs.** It returns the tab's screen instead of an error.
- **A slow or stuck opencode or Codex no longer delays Claude.** Their session lists are refreshed in the background with an
  8-second limit, and the last good list is shown meanwhile.
- **Settings fits a 1080p screen again.** Codex and opencode permission modes share one section.
- **Maintenance:** the terminal-groups check script now works when started by a relative path; the update hand-off ledger records the 5.0.17 build.

## [5.0.17] - 2026-12-13

### Fixed

- **Claude sessions use the up-to-date Claude CLI.** Sessions that Muya opens (resume, attach, split, ⇧⌘C, and agents' open_session) now use the newest Claude CLI that works on your Mac, the same one New agent uses, not an older `claude` that happens to be first on the shell's PATH.
- **The selected terminal keeps its screen after a restart.** After Muya restarts, the selected terminal no longer pushes its screen into scrollback.
- **The Schedules list no longer misses a refresh** when other background events arrive.

## [5.0.16] - 2026-12-12

### Added

- **Muya asks for folder access once, up front.** macOS used to ask about Documents, Desktop and Downloads one at a time,
  in the middle of your work. Now a card on first launch explains what is coming and asks for the three folders in one go.
  After this update the card appears once on first launch, and terminals you already have open keep working. Settings now
  has a Folder Access section, under Startup, that shows each folder's state with Allow access, Ask again and Open Settings. If you said
  "Don't Allow" earlier, the card can ask again, and it tells you when macOS has to be told in System Settings instead.
- **Terminal groups.** Right-click a terminal and choose "Group…" to bundle terminals into a named group. The group shows as a
  folder row under a GROUPS heading at the top of the agents list, collapses with one click, and its header shows when a member
  waits for you. A split can sit inside a group. Groups are remembered across restarts and updates; ⌘1-9 still counts the cards you see
  from top to bottom.
- **Colours and fonts in the Aa popover.** Pick the terminal colours and the font from the same popover as the text size, and
  choose the terminal's font family.
- **An MCP page in the rail.** MCP servers and the gateway card have their own place in the left rail.

### Changed

- **⇧⌘B shows and hides the Agents panel.** Plain ⌘B no longer does anything, so it cannot reach a terminal by accident. The
  View menu shows the new shortcut.

### Fixed

- **A Claude tab's title follows /rename again.**
- **A session stays "Working" while its background shells or agents run**, and a scrolled-up Claude session keeps its agent count.
- **The agents filter tabs fit the column** instead of spilling over its edge.

## [5.0.15] - 2026-12-10

### Added

- **Agents can find Muya's tools by what they do.** Muya's agent server now lists three more tools next to the
  45 it already had: `search_tools` (describe what you want to do and get the matching tools), `describe_tool`
  (the full description and input schema of one tool) and `run_tool` (run a tool by its id). The 45 existing tools,
  their names and their results are unchanged, and `run_tool` returns exactly what the tool itself returns. A new
  option `"mcpToolMode": "compact"` in `~/.claude/muya-app.json` lists only seven tools (the three above, plus
  `list_sessions`, `send_to_session`, `bridge_send` and `usage`) and leaves the rest to be found with search; the
  default stays the full list.
- **Calls through the gateway are recorded locally.** Each use of `search_tools`, `describe_tool` or `run_tool`
  adds one line to `~/.claude/muya-audit/` (one file per day, kept 30 days and at most 50 MB, readable only by
  you): which tool, when, how long, whether it worked, and which Claude session asked, when Muya can tell. The
  record holds argument names and sizes only, never a value, a search text or a result. Direct calls of a tool are
  not recorded. Recording never changes or delays a result.

- **An "MCP Gateway" card on Resources → MCPs.** Switch the tool list between Full and Compact for sessions you
  start afterwards, and see the newest calls that went through the gateway (time, session, tool, outcome). Scheduled
  Claude jobs that Muya starts keep the full tool list in Compact; a schedule that types into a running session
  follows that session.

### Fixed

- **The Resources page responds at once and its details scroll.** Clicking a row, focusing the window or a
  background refresh used to redraw the whole list, so a click could take close to a second with a few hundred
  items. A click now only moves the selection. The details pane (status and fields of the selected item) was cut
  off when it was taller than the window; it now scrolls.

### Good to know

- **A permission rule or hook written for one Muya tool does not cover that tool when it is called through
  `run_tool`.** Claude Code and Codex match permission rules on the tool name they see, so a rule for
  `mcp__muya-mcp__get_secret` does not fire for `mcp__muya-mcp__run_tool`, and an allow rule for
  `mcp__muya-mcp__run_tool` allows every Muya tool. If you keep permission rules for Muya's tools, add one for
  `mcp__muya-mcp__run_tool` as well. Agents are told to call a listed tool by its own name.

## [5.0.14] - 2026-12-10

### Added

- **The Resources page now shows everything your agents can use, in one list.** Every MCP server, skill, agent,
  hook and plugin that Claude Code, Codex and opencode find in their config files is listed with the tool it
  belongs to, where it comes from (global, a project, a project file or a plugin) and whether it is active,
  disabled, overridden or blocked. Pick a project in the new Workspace picker to see what applies there, or open
  Compare to see the same item across tools and projects. Secret values (env values, headers, tokens) are never
  shown. The scan runs in the background, so the window never freezes while it works.

### Fixed

- **Muya no longer crashes when a button disappears while you are still holding the mouse on it.** Closing a
  card or pane mid-click used to crash the app.
- **Updating from 5.0.13 keeps your sessions.** 5.0.13's terminal service was missing from the list of builds
  a new version may take sessions over from, so an update from it would not have carried them across.

## [5.0.13] - 2026-12-08

### Added

- **Your sessions come back after a restart or a crash.** If your Mac reboots or Muya's terminal service stops,
  Muya reopens your sessions in their folders with their earlier output, and resumes agent conversations. Programs
  that were running do not survive a reboot. The stored output is encrypted, with the key in your Keychain.

### Changed

- **Updating from 5.0.12 or earlier keeps your sessions, but may trim older scrollback.** Your sessions and
  their programs keep running through the update, along with their recent output (the last 1 MiB). Until you
  have closed all your sessions once, older output may be cut whenever Muya's background service restarts;
  after that, the full scrollback is kept.

### Fixed

- **Connecting to a server from the SSH page now takes you to the new terminal.** The tab used to open in the
  background while the SSH page stayed in front, so it looked as if nothing had happened. Connect now switches
  to the Control page with the new session selected, as classic Muya did.

## [5.0.12] - 2026-12-05

### Fixed

- **`ssh_scp` downloads work through PSMP again.** A download from a PSMP server failed with "invalid user
  name" whenever the target account was an AD name such as `user#domain`, because scp refuses a `#` in the
  user of a remote source. Muya now passes the PSMP login to ssh as an option, so downloads and uploads use
  the same path.
- **A target server refusing PSMP's login is now named in the error.** When PSMP accepts the vault password
  but the server behind it refuses the login, `ssh_session_open`, `ssh_run` and `ssh_scp` now say so: the
  target account is usually locked or its vault password is out of date. Before, this looked like a Muya
  failure with only the raw end of ssh's output.

## [5.0.11] - 2026-12-05

### Added

- **SSH logins can be followed in the debug log.** With Settings › Debug log on, `ssh_session_open` writes
  every step of the login: what the server printed, which prompt got the password, why Muya typed nothing
  more, and how it ended. `ssh_run` and `ssh_scp` write every prompt ssh asked, whether a one-time code
  was withheld, and the exit, timing and end of the error output. The password is never in the log, and
  commands are logged by program name and length only.

### Fixed

- **`ssh_session_open` no longer locks the account.** After sending the password it kept typing its
  shell-ready check every two seconds into whatever came next. If a password prompt came back (a
  rejection, or a second login), each line counted as a failed login: up to about 45 in 90 seconds.
  Nothing is typed at a prompt any more, and never before the output has gone quiet.
  A rejected password stops the attempt at once. An ssh that exits early is reported right away, and a
  timeout shows the last thing on screen (the password masked).
- **`ssh_scp` accepts files in your workspaces again.** The native app never told the background
  service which folders are workspaces, so every local path was refused with "no workspace roots are
  configured". It now sends the folders from the Workspace menu on connect and whenever they change.
- **Failed SCP transfers now report a failure.** An unsuccessful or timed-out `ssh_scp` call includes its exit code and diagnostic text in the agent response.
- **Closed SSH sessions are cleaned up on use.** The next command reports that the connection ended and removes the stale session instead of keeping it until idle cleanup.

## [5.0.10] - 2026-12-05

### Added

- **Codex is now an agent option in Muya.** Launch it with its own permission and worktree settings, continue a known conversation from Sessions, use Codex in schedules and resources, and manage it through the command center. Claude settings remain separate.

### Fixed

- **Open files stay where you put them.** Selecting a file no longer reorders the Files list or moves its scroll position. Opening another document from Finder, or switching pages and returning, keeps the files that were already open.
- **Existing terminals return after an update.** If Muya starts before its terminal service is ready, it now retries the empty session list and finds the running sessions without requiring an app restart.

## [5.0.9] - 2026-12-04

### Added

- **A schedule can run once.** Beside "every few minutes", "daily" and "weekly" there is now
  **Once**: a date and a time, one run, nothing after it. The editor shows a date field, the card
  reads "Once, 5 Dec 2026 at 08:00", and an agent can create one with `schedule_create`. A moment
  that has already passed is refused, and a one-off missed while Muya was closed is skipped — the
  same rule a missed daily run follows.
- **Settings uses a fourth column** where the screen is wide enough, so the whole page fits on a
  1080p screen without scrolling. It still falls back to three, two or one column as the window
  narrows.

### Fixed

- **SSH through CyberArk PSMP failed for agents** with "stored credential not found", while the very
  same server connected fine from the Servers page. A server's password is remembered by id when you
  pick it in the Password Store and by name when an agent adds the server; only the Servers page
  understood both. `ssh_open`, `ssh_run` and `ssh_scp` now do too.
- **The agents list is as compact as it used to be.** An idle session is one line again, not a
  three-line card, and past twenty sessions every row is one line — a long list is a column you can
  scan instead of a page you scroll.
- **The Password Store unlocks in one step again.** The master password field is back on the page:
  type it, press Return or Unlock. The separate window is only used for creating the store.
- **Text no longer runs out of its box.** Three explanations in Settings ended mid-sentence, and the
  "Turn on Auto-allow?" card cut its message at the edge: every wrapping line now measures itself at
  the width it really gets. The terminal's centred message also stopped lying under the Schedules,
  SSH and Files screens.

## [5.0.8] - 2026-12-03

### Added
- **Markdown files are made to be read.** A `.md` file used to arrive as one long run of text: tables came out as rows of `|` characters, code sat in a ragged grey smear, a quote was only an indent, `- [ ]` showed as brackets, a rule was a row of dashes, images did not appear, and on a wide window the lines ran from edge to edge. The rendered view now sets the text in a measured column that stays readable however wide the window is, draws real tables with their column alignment, puts code in a padded block in the editor's own colours, puts a bar next to a quote, shows ☐ / ☑ for task lists, shows images that sit next to the file, dims the `---` header our documents start with, and finds text with ⌘F. Edit / Preview still switches to the editor.
- **Format Document (⌥⇧F).** A new Format button in the editor lays out JSON, XML, HTML, SVG and CSS: a minified file becomes a tree you can read, with the file's own indentation. JSON keeps its keys in their order and its numbers and escapes exactly as they were written. A file it cannot read without guessing is left untouched, and it says which line and column stopped it. For languages where a wrong guess would break code — Swift, Rust, Python, YAML, JavaScript, shell — the button stays off and says so, rather than reformatting them badly.

### Fixed
- **Muya is back in the menu bar, and closing the window no longer quits it.** The little panda next to the clock was gone, and the red close button shut Muya down with its sessions — although Settings said "Keep running when the window is closed" and had it switched on. Closing the window now only hides it: the sessions, the schedules and the agents go on, and the menu bar icon brings Muya back (Open Muya), opens Settings or quits for good. Clicking Muya in the Dock brings it back too. Turn that setting off and the close button quits, as it says.
- **Muya ships with its own fonts and its menu bar icon again.** The released package was put together from the app's binary alone, so the IBM Plex Sans and JetBrains Mono it carries never reached it: every Muya 5 so far quietly drew itself in the system font and the terminal in Menlo. The package now carries them, and the release refuses to go out without them.
- **The two fixes 5.0.7 promised are really in it this time.** 5.0.7's package was built from the previous version's app, so ⌘T still opened a terminal inside an old split and an update still came up as a second Muya — the notes said otherwise. Both fixes are in this build, and the release now refuses to go out if the app it packages is older than the code it was built from.
- **A file opened from Finder shows up where files live.** Double-clicking a file, "Open With → Muya" or dropping one on the Dock icon opened it behind whatever screen you were on, so it looked as if nothing had happened. It now brings up the Files screen with the file in it — the same screen ⌘O and the FILES list use.
- **Tab works in the editor.** Pressing Tab with lines selected replaced everything you had picked with a single tab character, and Shift-Tab did nothing at all. Tab now moves every line you picked one step in, Shift-Tab takes that step back, and a plain Tab at the cursor inserts one step — in the file's own indentation, so a two-space file stays two spaces. (In the terminal Tab is unchanged: it still goes to the shell for completion.)
- **Return keeps the indentation.** The editor started every new line at the far left, so indented code had to be re-indented by hand. A new line now begins under the line above, one step deeper after a line that opens a block, and in the file's own indentation — tabs stay tabs, a two-space file stays two spaces. Every cursor in a multi-cursor edit keeps its own line's indentation.

## [5.0.7] - 2026-11-26

### Fixed
- **An update is one Muya again, not two.** The new version used to open beside the one you were using: two icons in the Dock, two windows, and the old one closing under your hands. It now comes up out of sight and takes the old copy's place the moment it quits — the app closes and comes back as the new version, the way Muya 4 did. Your terminals and their output come through it unchanged.
- **⌘T opens a terminal of its own, not one inside an old split.** A split you made in an earlier run was remembered by the terminal's number alone, and numbering starts over every time Muya's terminal service restarts. So the next terminal you opened inherited that split and appeared next to another one you never asked for. Splits are now remembered per terminal and per process, and a split whose terminals are gone is forgotten.
- **Updates download again on a Mac whose curl was pointed at a project's own certificate.** 5.0.5 made Muya's update check ignore that setting, but the download itself still read `~/.curlrc`, so "Install & Restart" ended with `curl: (77) error setting certificate verify locations`. Muya's own downloads now ignore it everywhere, and use the certificates macOS trusts.

## [5.0.6] - 2026-11-26

### Fixed
- **The Files screen shows the file you opened.** Opening a file left "No file open" sitting on top of it: the file really was open — the list marked it, the editor had it — but the empty state covered the whole area, so it looked as if nothing had happened, or as if the file had closed again. It steps aside for the file now and comes back when the last one is closed.
- **Open files are listed on the Files screen only.** 5.0.5 also showed them under Control, where they do not belong.
- **The open-file rows match Muya 4 again.** Each row carries its file-kind icon, the unsaved dot sits next to the × instead of pushing the name, the full path shows as a tooltip, and middle-click closes a row like a browser tab.

## [5.0.5] - 2026-11-26

### Fixed
- **You can read a session's past while it is still working.** Scrolling up in a busy terminal threw you straight back to the bottom with the next line of output, so following what Claude had already done was impossible until it stopped. Scrolling back now holds its place; the view starts following the newest output again as soon as you return to the last line, type, paste, or reopen the session. A full-screen program that draws its own window still keeps the whole screen to itself.
- **The screen no longer shifts after switching back to a session.** Coming back to a session rebuilt its screen without the empty lines below the cursor, so everything sat lower than the program believed: a line was drawn over the one above it, a box was finished in two pieces, and what you typed turned up in the wrong place. The rebuilt screen now matches the real one line for line, cursor included.
- **File and folder paths in the terminal are useful again.** A path in terminal output is underlined when you point at it and offers the same actions as before — Open in Muya, Reveal in Finder, Copy Path, New Terminal Here for a folder — by click or right-click. A relative path is resolved against the folder the session is actually in, so it opens the right file. A program that uses the mouse itself keeps its clicks; hold Shift to reach the path instead.
- **Choosing a workspace shows only its sessions again.** The menu in the title bar listed your project folders, but picking one changed nothing: every list still showed every session, and there was no way to ask for all of them. The menu now opens with "All workspaces", and your choice filters the agents list, the grid, the command palette and the session shortcuts. A session in a subfolder of the chosen project, or in one of its git worktrees, belongs to it. Sessions outside the choice keep running — they are only not listed — and the choice is remembered.
- **A permission question Claude could not draw in full is answerable again.** When the dialog did not fit, Claude wrote its own "8 more lines" into it, and Muya stopped recognising it as a question at all: no approval card, no notification, no Allow button. The session sat there waiting and the only way on was typing in the terminal. Muya reads those dialogs now, and when you answer one it checks that it really went away: if the keypress did not take, it moves Claude's own selection to your answer and confirms it, and if the dialog is still there after that it tells you instead of silently trying forever.
- **Open files stay in their own panel, and clicking one opens it.** With more than a few files open, their cards were drawn past the bottom of the list and over the FILES section below, so the panel looked as if it were behind the files. Long names ran under the × and past the edge of the card, and since the close area was the right end of the card, clicking the visible part of a long name closed the file instead of opening it. The list stays in its panel and scrolls now, names are shortened to the room they have, and only the × closes. Opening a file from Control is no longer invisible either: the open files appear above the FILES section there too, with the current one marked.
- **The update check no longer depends on how your Mac's curl is set up.** Muya asks GitHub for the update feed with curl, and curl took its certificate settings from the machine — so a Mac that points those at a project's own certificate file stopped updating as soon as that file moved, with "network error: curl: (77)". Muya's own requests use the system's certificates now; your curl setup is untouched.

### Added
- **One default permission mode for every session.** The permission mode could only be picked in the New agent dialog, and it was forgotten as soon as the dialog closed; everything else started Claude the same fixed way. A session you ran without permission prompts came back asking for them after a restart. Settings now has "Default permission mode", and new sessions, the ones Muya resumes, forks, the ones an agent opens and Resources' "create with Claude" all follow it — Bypass among them. Picking a different mode in the New agent dialog is still a one-off for that session. A session Muya kept running in the background is re-attached rather than restarted, so it keeps the mode it started with until it next starts.

### Changed
- **A stored password now explains how to use it.** Asking for a secret hands back a placeholder, never the password itself — but nothing said that the agent's own commands and files do not fill it in, so agents wrote the placeholder into config files and wondered why the login failed. The answer now says so in its first line and shows the three ways that do work. A locked store also says what to do about it: unlock it in the Password Store tab with Touch ID, and that it locks itself again after fifteen idle minutes.

## [5.0.4] - 2026-11-26

### Fixed
- **Your sessions recognise each other again.** Muya could no longer tell which session a request came from, so every one of them counted as a stranger: a session could not send a message to all of them at once, a message it did send arrived stamped as coming from an unverified session, and a session you opened from another could not even answer back. Muya now works out which session a request belongs to from the process it came from, which the caller cannot fake.
- **An agent can close the terminal tabs it opened.** It could open a plain shell tab but never close it again — the only way out was typing `exit` into it. Tabs you opened by hand are still only yours to close, and that ownership now survives restarting Muya.
- **Something that needs no password no longer asks for the Password Store.** A plain web request, or running a script with no stored secret in it, was refused while the store was locked. The store is only needed now when the call actually uses a secret from it; secrets stay redacted and every use is still logged.
- **A damaged server list says so.** If the file holding your SSH servers were corrupted, agents were told you simply had none. They now get an error, so nothing is silently treated as empty.

### Security
- **A session's identity can no longer be claimed by something else.** A program on this Mac could announce itself as any session it liked and take on that session's rights — typing into its tabs or reaching its stored secrets. Identity now comes only from what the system itself reports about the calling process; announcing a name buys nothing. Claimed identities the system does not confirm keep receiving notifications, so nothing legitimate breaks.

## [5.0.3] - 2026-11-26

### Fixed
- **Muya's own tools reach Claude again.** The helper Claude talks to Muya through was copied once, the first time Muya ran, and never replaced — so every improvement to those tools since mid-November never arrived, however many times you updated. On this Mac it was two weeks old. Muya now replaces it whenever it differs from the one inside the app, and the helper reports its own version so a stale copy can be spotted. This is why scheduled tasks ignored the model and effort you chose, and why newer tools were missing.
- **Asking for a plain terminal gives you a plain terminal.** An agent could ask Muya to open a shell; the request was accepted and a Claude session opened instead, because the "kind" of session was quietly ignored. It is honoured now, and an unknown value is refused instead of silently doing something else. Anything a tool does not understand is now refused rather than dropped.
- **A message sent to another session actually arrives.** The default way of sending returned instructions for sending instead of delivering anything. It delivers now, and tells you what it did.
- **Closing a session closes it.** "Closed session" was reported while the tab stayed open: Muya asked for a close in a way nothing was listening to. The tab now closes, and the background service closes the terminal itself as a backstop.
- **Typing into a terminal runs the command.** Text sent to a session ended with a newline, which a Claude prompt treats as a line break rather than as Enter, so the command sat there unsent.
- **An agent can read a terminal's output.** Reading a plain terminal used to fail with "no transcript found". It now returns the recent output, and a session with nothing to read says so in plain words.
- **Sessions an agent opened stay closable after a restart.** The record of which sessions an agent opened was kept in memory, so updating Muya lost it and the agent could no longer close its own tabs. It is kept on disk now. A tab you opened yourself still cannot be closed by an agent.

## [5.0.2] - 2026-11-20

### Added
- **Agents can now use a stored secret without seeing it.** `get_secret` explains exactly what to do with the placeholder (it is not substituted inside a command you type yourself), and a new `http_request` tool makes the call for them: `{{muya-secret:NAME}}` in the URL, a header or the body is filled in by Muya when the request is sent, and the reply is scrubbed of the value. `run_with_secrets` and `muyactl secret exec` keep working and are now shown with a copy-and-paste curl example.
- **Password Store looks and works like classic again:** per-group cards, Export backup, per-card Export, Import SSH key, Import credential and Touch ID on/off. Export and import are operator-only (agents are refused).
- **Password Store: Show, Copy, Edit, Delete and Lock.** Your old (classic) passwords are listed with their user name and group, can be shown for 30 seconds, copied (the clipboard is cleared after 30 seconds), edited with every field, and deleted. Kind `api_key` is available.

### Fixed
- **A copy of Muya that runs no background service of its own stops telling you to change Login Items.** A build started by hand or from a development folder has no service to repair, but it still showed the "switch Muya on under Allow in the Background" message and tried to register the agents again — advice about the installed Muya, coming from a copy that was never going to have a service. Such a copy now simply says it is not connected, and touches nothing.
- **The SSH page looks and works like the one you know again.** The Servers tab shows how many servers you have and an Add server button, a search field, and your groups as sections you can fold away, each holding your servers as cards — the name, then `user@host:port` with the connection type and where the login comes from, and a Connect button with edit and delete beside it, instead of a table with buttons underneath. PSMP jump-server profiles are back where they were, in a card at the bottom of the same tab, so there is no separate PSMP tab.
- **Settings uses the width of your screen.** On a wide window it now lays its sections out in up to three columns and grows to the height your screen allows, instead of staying a narrow strip you scroll through. On a small window it falls back to one column.
- **Updating a secret in the Password Store works again** (it used the wrong field name and was refused by the background service).
### Fixed
- **SSH & Passwords: Connect works for every server type.** A server whose login comes from the Password Store or CyberArk, and every PSMP server, now opens in a new tab with the password filled in for you, the same as in Muya Classic. An ordinary password prompt is answered once; a PSMP one-time-code (OTP / RADIUS) prompt is left for you to type. The password never appears on screen, in logs or in what agents see. The "PSMP connections need the daemon…" message is gone.
- **Agents can open and type into SSH tabs again.** `ssh_open` and `ssh_send` now work in Muya Native, including password and PSMP servers, and CyberArk logon, test and account search are served by the background service.
- **Idle agent SSH sessions are closed again.** An `ssh_session_open` session the agent forgot to close is now closed after 30 minutes without use (checked every 5 minutes), as in Muya Classic, instead of staying open for as long as Muya runs.
- **Muya no longer quietly uses another copy's background service.** If you had two copies of Muya (for example one in Applications and one on the Desktop, or an older release), the copy you opened could end up talking to the other copy's old background service. It looked fine, but the newer fixes were missing, for example Claude's text could sit one row off with leftover rows on screen. Muya now checks which copy and which release the service belongs to. If it is not this copy, Muya switches to its own service by itself: it restarts the service from this copy and opens your sessions again, resuming Claude conversations where it can. The copy you are running wins.
- **If the switch cannot be done, you are asked with a clear message.** The dialog names both copies and their releases, says why the automatic switch failed, and has one button, "Use this copy's service". "Later" is still there if you want to keep things as they are.
- **Moving Muya to another folder (for example into Applications) no longer leaves it stuck on "Starting the background service…".** macOS reported a spawn failure and the background service would not start again: it looks the service up by the app's identifier and could pick another copy of Muya (an old build folder, the previous location) that does not contain it. Neither restarting nor Login Items helped. Muya now finds every copy with its identifier, registers this one with macOS again (the other copies stay on disk), and registers its background service from scratch, even when Login Items already says it is on. If that does not work it shows every copy with its path and release, which one macOS uses, and one button, "Use this copy's service".
- **Files section: one click now works.** A single click on a file opens it, a single click on a folder opens or closes that folder, and clicking never closes the whole Files section. Before, only the little triangle or a double-click did anything.
- **The footer "status fields" menu is compact again.** Rows are the same height as other Muya menus, labels sit on the left with their live value on the right, section headings match, and the list is only as tall as it needs to be (it scrolls past 460 px).
- **Settings is wider, not taller.** On a window wide enough it shows two columns of sections side by side (960 px) instead of one long narrow strip; small windows keep the single column.

## [5.0.1] - 2026-11-20

### Added
- **A Claude tab that ends badly now tells you why.** If Claude stops with an error, is killed by the system, or quits within a few seconds of a resume, the tab stays open and shows what happened: the exit code or signal name (for example SIGABRT), the last lines it printed, and two buttons: Resume (starts `claude --resume` again in the same folder) and Close. A normal `/exit`, and a plain shell tab you close with `exit`, behave exactly as before.
- **A quiet check before Claude starts.** Muya tries `claude --version` and `node -e 0` the same way the new tab will run them. If Claude cannot run it shows the path it tried; if node is broken (for example after a Homebrew upgrade) it warns that hooks and MCP servers may fail, with the first line of the error. It only warns, never blocks, and each check gives up after 2 seconds.

- **A session that only has background agents running now shows Working.** When the main turn is done but subagents are still running ("Waiting for N background agents" or the agent list under the input box), the session reads "Working · N subagents running" instead of Idle; a permission prompt still wins, and finished agents stop counting.
### Fixed
- **Safer scrolling.** The font handling behind an app crash seen while scrolling the Sessions page was hardened.
- **Switching back to a session keeps its cursor exactly where it was** after a line that fills the whole width.
- **The Agents column keeps its width** instead of shrinking or jumping.
- **The Allow/Deny bar only shows while the chat is open.**
- **Auto-allow now handles several permission prompts at once**, including back-to-back ones.

### Added (sessions rail)
- **A sessions rail with keyboard shortcuts.** Jump between sessions with the Control-Option shortcuts.

## [5.0.0] - 2026-11-19

### Changed
- **Muya is now the native app.** The window, the terminals, the editor and the background service that keeps your sessions alive are all built natively for the Mac, and they replace the old app in the same place: the same name (`Muya`), the same folder, the same Dock icon.
- **macOS keeps every permission you gave Muya.** The new app is signed with the same identity as the old one, so Files and Folders, Accessibility, Screen Recording, Full Disk Access and notifications stay on. You are not asked again.
- **Updating is the button you already know.** On Muya 4.1.22 choose Restart when the update banner appears, or use Muya > Check for Updates. Your workspaces, schedules, servers, vault and saved sessions come along. macOS may show one "background item added" notice for the new background service.
- **Muya Native beta users move to Muya.** The beta app updates itself once more and then becomes `Muya` in the same folder; the old beta app goes to the Trash. Its settings, login items and background jobs are cleaned up.

### Added
- **Return to Muya Classic (4.1.22).** In Settings > Updates and in the Muya menu. It downloads the classic 4.1.22 build, checks it is genuine (publisher, notarization and a fixed checksum), swaps it in the same place and keeps your data. Muya 4.1.22 will show the update banner again later; it never installs 5.0.0 by itself.

### Fixed
- **No leftover background jobs.** After Muya replaces or is replaced by another version, the old background service and classic's scheduler job are stopped, so nothing keeps retrying a program that is gone.
- **The new app starts cleanly after classic's updater.** Muya starts itself once more through macOS so its background service accepts it.

### Removed
- **Side-by-side install of classic and Native.** There is now one Muya. Use Return to Muya Classic to go back.

## [4.1.22] - 2026-11-16

### Changed
- **Big files now open with full colors and every editor feature, up to 50 MB.** Before, syntax highlighting, the minimap, word wrap and diff switched off from 1 MB. Now a 20 MB JSON opens in about 0.2 seconds, colored, and typing stays smooth. From 50 MB the file opens as plain text but you can still edit it; above 128 MB Muya asks first and then shows the first 16 MB. A file with one extremely long line (over 2 MB, like a minified script) opens as plain text at any size, because coloring it would freeze the editor. Markdown preview now works up to 1 MB (was 512 KB). A notice bar appears only when a feature is off, and it says which limit was hit.

### Fixed
- **Switching to Muya Native now lands where Muya already is.** Native takes the exact place and name of the Muya you are running (Desktop, a renamed copy, an external drive, Applications) instead of always going to `/Applications`, which failed with "Permission denied" when that folder was not yours.
- **Muya Native updates install where the app is, too.** The update finds the app you actually opened (even through a shortcut) and replaces it there, under the same name.
- **Clear messages, nothing half-done.** Before anything is downloaded, Muya checks it may write to the app's folder. If not, it tells you which folder and what to do (move the app somewhere you own). If macOS blocks the change, the message names the setting to open (System Settings > Privacy & Security > App Management). A failed copy never leaves a broken app behind: the old one is put straight back.

## [4.1.21] - 2026-11-12

### Added
- **Try the Muya Native beta.** After an update check, Muya offers the new native Mac version once ("Try it / Not now / Don't ask again"); the same offer lives in Settings > Beta. Muya Native replaces this app: it is downloaded, its checksum and Apple signature (developer, notarization) are verified before anything is touched, then this app moves to the Trash and Native opens with your workspaces, settings, schedules and servers. If anything fails, nothing changes. If sessions are running you are told they will be closed and can pick another time. Native has "Switch back to classic Muya" and updates itself. Nothing is sent anywhere except the GitHub download.

### Fixed
- **Opening a big file no longer freezes Muya.** A 3 MB Markdown file froze the window for 1.5 s (5 MB: 2.8 s, longer on a slower Mac) because the whole file was parsed and drawn at once. Now the size is checked first: from 1 MB the editor shows plain text with highlighting, minimap, wrap and diff switched off (with a banner saying so); Markdown over 512 KB is not rendered (a button opens it as text); a file over 8 MB asks first — "Open anyway" shows its first 8 MB read-only, or open it in another app; a binary file is never read as text. Normal files behave as before. The old hard 5 MB limit is gone.

### Removed
- **The animated panda in the sidebar.** Measured in WebKit, it alone kept about a third of one CPU core busy whenever it was on screen (about 5% without it), and that load also made screen switches stutter. The menu bar icon stays.

### Changed
- **Less CPU while Muya sits idle.** Muya asked the `claude` CLI for the session list from several places on separate timers, each ask a new process taking up to a second and a half. The answer is now shared for 5 seconds and the file-tree list asks every 20 seconds instead of 8. Tools that agents call (list, send to, close a session) still always get a fresh list.
- **Smoother session switching.** A terminal you switch back to keeps its GPU renderer instead of rebuilding it (the 6 most recent hidden ones stay ready), and a hidden terminal keeps its size instead of being resized twice on every switch — each resize made Claude redraw its whole screen. Measured in WebKit: a switch settles in about 65 ms instead of 95 ms.
- **Busy background sessions no longer drag the window down.** Output of a terminal you are not looking at is now written in one go every 150 ms instead of chunk by chunk — the macOS web engine pays for every write, not for every byte. In a load test with 7 busy sessions the window went from 20 to 62 frames per second, and with 25 busy sessions typing feedback went from ~350 ms to ~25 ms. The terminal you are looking at still shows every chunk at once.
- **Soft transitions.** A terminal, split pane or page coming into view fades in over 140 ms instead of appearing in one hard cut. Off when macOS "Reduce motion" is on.
- Background session tabs check their screen for "working / needs a decision" once a second instead of three times; the open tab is unchanged.
- Fewer needless redraws: the touched-files panel, branch list and file-collision check no longer redraw the window when nothing changed, and the touched-files panel stops polling while the window is hidden.

## [4.1.20] - 2026-11-02

### Added
- **Drag a session out of a split.** Drag a session from a split to empty space in the agent list and it leaves the split. While you drag, the list is outlined and the label reads "· out of split".
- **Focus one pane of a split.** Each pane's title row has a focus button: that pane fills the terminal area while the others keep running. The same button (now a restore icon) brings the split back. Picking another session also ends the focus.

## [4.1.19] - 2026-10-27

### Fixed
- **Dragging a session in the agent list works in the app.** In 4.1.18, dragging a session showed the "Drop to open" file screen and nothing happened on release. The list now drags on its own: a small label follows the pointer, the row under it is outlined, and releasing reorders or makes the split. The "Drop to open" screen now shows only when you drag files or folders in from Finder.

### Changed
- The README now describes dragging sessions into a split and unattended `open_session` sessions.

## [4.1.18] - 2026-10-27

### Added
- **Drag a session onto another to put them side by side.** In the agent list, drop a session onto the middle of another session and the two become a split, shown right away, even when they work in different workspaces. Drop onto a split's header to add a session to it. Dropping between sessions still reorders, and dragging a session out of a split to a spot between other sessions takes it out.

## [4.1.17] - 2026-10-26

### Changed
- **Sessions an agent opens run on their own.** A Claude session opened through `open_session` no longer stops to ask you questions or to approve a plan. It decides by itself and, when it finishes or gets stuck, writes a short report into the terminal of the session that opened it. An agent can still open a session you drive yourself (`unattended: false`). The agent that opened it is reminded that following it is its job, not yours.

### Fixed
- **Clean up sessions** no longer says "no session is larger than 50 MB" when big sessions exist but are open. It now says how many match and that they are left alone because they are open or were just used.

## [4.1.16] - 2026-10-26

### Added
- An agent can open a new session **split next to its own terminal** (`open_session` with `split: true`) instead of in a separate tab.

### Changed
- New Claude sessions now start in **Auto** permission mode instead of Bypass. Muya applies this when it launches, resumes or splits a session, and New Agent now selects Auto by default. In Auto, safe actions are approved automatically and risky ones still ask. Bypass is still available in New Agent.

## [4.1.15] - 2026-10-25

### Fixed
- **Recent** no longer lists every open session after a restart. It now goes by the last message in each conversation, not by Muya reopening it at launch.

## [4.1.14] - 2026-10-25

### Added
- The agent list has a **Recent** tab next to Waiting and Working: it shows the sessions that worked, waited or had their conversation updated in the last 6 hours. It remembers across restarts.

## [4.1.13] - 2026-10-22

### Added
- **Every session in the Agents list has a small × in its top-right corner** that closes it in one click (it still asks first when there are unsaved changes).

### Changed
- **With more than 20 sessions open, the Agents list shows each one on a single line**, so long lists stay easy to scan. Waiting and working sessions keep their colour; hover a row to see what it is doing.

### Fixed
- **The right-click menu no longer runs off the bottom of the window.** On the last sessions of a long list, "Close agent" was cut off and could not be clicked; the menu now moves up to stay fully on screen.
- **New terminals no longer fail with "pty spawn failed: Too many open files" after a long day.** Opened from Finder or the Dock, Muya was held to macOS's limit of 256 open files; it now raises that at start. Closing a tab also cleans up its shell properly instead of leaving a dead process behind for as long as Muya runs.

## [4.1.12] - 2026-10-18

### Added
- **A panda lives in the sidebar**, under Schedules. While nothing runs it sleeps on its bamboo and now and then rolls down a hill and gets dizzy. While your agents work it takes turns playing a game, snapping bamboo over its knee, eating tofu, eating mantı with a spoon, and once in a while it farts and runs away. It hides on short windows and pauses while the window is hidden; Settings → Appearance → "Panda in the sidebar" turns it off. Animations by bilal shehzad and Abdul Latif (LottieFiles, Lottie Simple License).
- **Sessions shows how much Claude's saved sessions take** — count, total size, how many are 30+ days old or over 100 MB — and turns amber when it's enough to slow things down. **Clean up…** picks old or big sessions to **archive** (moved out of Claude's folder, restorable from the Archived tab) or **move to the Trash**. Each past session also has Archive / Move to Trash in its "…" menu. Running sessions and ones used in the last 10 minutes are never touched.
- **A once-a-day heads-up** when saved sessions get big ("Claude sessions use 2.4 GB"), with a button straight to Clean up.
- **Settings → Claude → Delete old Claude sessions after** (7 days to 1 year): sets Claude's own `cleanupPeriodDays`, so Claude removes sessions you haven't used for that long.

### Changed
- **Claude sessions no longer start with `--settings`.** Muya's footer data (model, context, cost, limits) now comes from a status line Muya adds once to `~/.claude/settings.json`; your own status line keeps running inside it, and a `claude` you type by hand in a Muya terminal feeds the footer too. Settings → Claude → "Claude status in Muya's footer" turns it off and puts your own status line back. If Muya is ever removed, your status line still works.
- Opening a past session's conversation reads only the end of the file, so huge sessions (hundreds of MB) open at once.
- **Workspace shortcuts are now ⌥⌘1–9 (⌥⌘0 = all workspaces), not ⌥1–9.** On a Mac, ⌥ and a number types a character on every keyboard (™, €, #, [ …), so the old shortcut kept getting in the way of typing. With ⌘ held nothing is typed, and nothing reaches a terminal either (⌃ and a number would have taken keys vim and other terminal programs use).

## [4.1.11] - 2026-10-17

### Added
- **Right-click menu in terminals and Claude sessions.** Copy, Paste, Paste as Path (spaces and special characters escaped, so a pasted path stays one word), Select All, Open Link (when the selection is a web address), Find…, Clear Scrollback, and Bigger / Smaller / Default Text Size. Right-clicking a file path in the output still opens the path menu. While the menu is open, ↑/↓ and Enter pick an item and Esc closes it; nothing you type reaches the terminal.

## [4.1.10] - 2026-10-17

### Fixed
- **Typing in an open file sometimes did nothing** (letters and Enter ignored, paste still worked). After switching away from a file and back — with ⌘1–7, ⌥1–9 or by picking an agent — the editor lost the keyboard without noticing. The first click into the file was swallowed, and if an accent or ⌥ key combination was half-typed at the moment of the switch, the file ignored every key until it was closed. The editor now always notices and keeps working.
- Opening or picking a file puts the keyboard in it straight away; no extra click needed.
- Closing the ⌘K search with Esc returns the keyboard to the file or terminal you were in, and Esc now closes the search even while the "Auto-allow?" suggestion is showing.

## [4.1.9] - 2026-10-16

### Fixed
- Closing an edited file twice in a row (⌘W pressed again while "Unsaved changes" was showing) no longer leaves a second, orphaned "Unsaved changes" window on screen after the file is closed.
- On Turkish, German, UK and similar keyboards, characters typed with ⌥ and a number (such as `#`, `$`, `[`, `]`, `|`) are typed again in files and terminals. The ⌥1–9 workspace shortcuts no longer swallow them; they still switch workspaces on layouts where ⌥ and a number types no plain sign.

## [4.1.8] - 2026-10-16

### Added
- **Review every change**: Changes now lists all changed files (not just three), and clicking one — or **Review diff** — opens a review window with every file's before/after diff; move with ← Prev / Next → or the `[` `]` keys. In Queue, "N uncommitted" and "N changed" open the same review for that project or branch, and a branch's changed files can be clicked.
- **File versions**: Muya keeps local versions of each file you edit — when you open it, when you pause typing (even unsaved) and when you save. Activity lists the versions of the file you're looking at; **File ▸ Version History** (⇧⌘H) compares any version with the file now and can restore it. Versions stay on this Mac (`~/.claude/muya-file-history`); `.env`, key files and files over 2 MB are never copied.
- **Auto-save** (Settings ▸ Editor, off by default): files are saved a second after you stop typing.

### Fixed
- Esc closes an open dialog even while the "Auto-allow?" suggestion is showing.

## [4.1.7] - 2026-10-16

### Added
- **Prompt history in the message box**: ↑ brings back what you sent before, ↓ goes forward again and finally back to what you were typing. Works across all agents; shell commands and agent prompts keep separate lists. ↑ only recalls when the caret is on the first line, so moving around in a multi-line message still works.

## [4.1.6] - 2026-10-16

### Changed
- The agent list's footer now also shows the workspace shortcuts (⌥1–9, ⌥0 for all), and the agent shortcut reads ⌘1–9 (it said ⌘1–7, but ⌘8 and ⌘9 already worked).

## [4.1.5] - 2026-10-16

### Added
- **Workspace shortcuts**: ⌥1–⌥9 switch to the 1st–9th workspace (in the Workspaces menu order), ⌥0 shows all workspaces. They work while a terminal has focus, just like ⌘1–9 for agents. The Workspaces menu shows each shortcut.

## [4.1.4] - 2026-10-15

### Added
- **Several times a day** (Schedules): a daily or weekly schedule can now run at up to 6 times a day — for example 09:00 and 19:00 — without copying it. Use **+ Add time** in the schedule's form; the card shows every time. Existing schedules are unchanged. The muya-mcp schedule tools accept the same through `extraTimes`.

## [4.1.3] - 2026-10-15

### Added
- **Menu bar icon**: when you close the window with the red button, Muya keeps running and a panda icon in the menu bar shows it. Its menu opens the window, opens Settings, or quits Muya.
- **Agent files in Activity**: the Activity tab now lists the files the selected Claude session's agent changed and read, newest first, with how many times. Click one to open it. (Files changed through shell commands aren't listed.)

## [4.1.2] - 2026-10-14

### Added
- **Run when Muya is closed** (Schedules page): an optional background service that runs your schedules even after you quit Muya or restart the Mac. It is off by default; turn it on only if you need it. macOS asks you once to allow it, and it shows up as "Muya" under System Settings → General → Login Items → Allow in the Background. While it runs, an open Muya window leaves the timers to it and still shows every schedule, runs Run now through it and keeps History up to date. Schedules don't run while the Mac is asleep, and the muya-mcp tools need Muya itself to be open.

### Changed
- Closing the window with the red button no longer quits Muya: the window hides, and your sessions and schedules keep running. Click Muya in the Dock to bring it back, ⌘Q to quit. Turn this off in Settings → **Keep running when the window is closed**.
- Schedules: a schedule added, changed or turned off in one Muya window (or by a Claude session) now reaches whichever Muya runs the timers within 15 seconds, and if that Muya quits, another open window takes the timers over.

## [4.1.1] - 2026-10-14

### Fixed
- Schedules: a scheduled prompt that needs the browser now works. Headless runs did not load Claude in Chrome, so a browser task reported success without doing anything. Each schedule now has a **Browser (Claude in Chrome)** option, on by default (also for schedules made in 4.1.0), so a scheduled run gets the same tools as your own sessions. Chrome must be open with the Claude extension connected when it runs.

### Added
- muya-mcp: `schedule_create` and `schedule_update` take the same `chrome` option.

## [4.1.0] - 2026-10-14

### Added
- **Schedules** (new page in the left rail, under SSH): run a Claude prompt on its own — every few minutes, every day at a time, or on chosen weekdays — in a folder you pick. It runs headless with your Claude settings, MCP servers and skills, while Muya is open (a run missed while Muya was closed is skipped).
  - Each schedule is a small card: on/off switch, Run now, History, Edit and Delete, with its last result, how many runs succeeded or failed, and when it runs next.
  - A report row on top: number of schedules, total runs, success rate and the last failure.
  - History shows every run (time, success / failed / timed out, duration, cost, scheduled or Run now) with its output. The last 100 runs per schedule are kept.
  - Per schedule: a timeout (the run and everything it started is stopped) and whether permission prompts are skipped. At most three schedules run at once; the rest wait their turn.
- The same Schedules features as muya-mcp tools, so a Claude session can manage them: `schedules_list`, `schedule_create`, `schedule_update`, `schedule_set_enabled`, `schedule_delete`, `schedule_run_now`, `schedule_history`.

### Changed
- Settings and the new Schedules dialogs share one set of modal parts (title bar, labels, switches, buttons), so they look the same.

## [4.0.19] - 2026-10-13

### Fixed
- Kanban was not empty on a first install: it showed plans from every project Claude Code had ever worked in on that Mac. It now shows only the folders you added to Muya, the worktrees Muya made, and the folders of terminals open in Muya.

## [4.0.18] - 2026-10-13

### Added
- Grid: each panel's header has a menu (the arrow next to its name) for choosing which session or terminal that panel shows. Nothing is closed: a session you swap out keeps running and can be picked again. A session already in another panel trades places.
- Grid: every panel has a Full screen button. It opens that session alone on the Control screen, where it carries on as before; "Split to grid" brings you back with every panel where it was.

### Fixed
- Grid: the chat toggle now shows in the grid footer too, and turning chat off hides the message box under every grid panel. Permission buttons still show when a panel needs an answer.

## [4.0.17] - 2026-10-13

### Fixed
- **"Open Muya at login" is listed as Muya.** System Settings → General → Login Items showed the item under the developer's name instead of Muya, because Muya added it as a background script. On macOS 13 and later Muya now adds itself the way regular apps do, so it appears as "Muya" with its icon under "Open at Login". If you had the setting on, Muya moves it over the first time it starts; nothing to do. If you had switched Muya off in Login Items before, turning the setting on opens that page so you can allow it.

## [4.0.16] - 2026-10-12

### Added
- **Auto-allow permission prompts.** Settings → Startup → "Auto-allow permission prompts" (off by default). When on, a Claude permission prompt you don't answer within 2 seconds is approved for you, in every session and every layout (tabs, grid, split); the Allow button fills up over those 2 seconds. If a different prompt replaces the one on screen, the 2 seconds start again for the new one. While it is off, a new prompt shows a suggestion at the top right for 30 seconds — close it with X, "Not now" or Esc (Esc doesn't reach the terminal there, and doesn't take Muya out of full screen). Its "Turn on Auto-allow" button is deliberately plain and far from Allow, so it can't be clicked by mistake.
- **Each terminal tab keeps its own command history.** ↑ in a terminal shows only that tab's commands, also after Muya restarts and restores the tab. Commands are saved as you type them, with the time. Your own zsh setup still runs as before. Claude, OpenCode and SSH tabs keep the shared history.
- **Sessions → Terminal History tab.** Next to Agent Sessions, a second tab lists what you typed in your terminals, grouped by day (Today, Yesterday, dates) with the time of each command. Expand a terminal to view all of that day's commands, download its whole history as a .txt file, reopen the terminal with its history, or delete it. Search works on terminal names, folders and commands. The list shows your 100 most recently used terminals with their latest commands, so it stays fast after months of use; View all and .txt load a terminal in full. Downloads are saved as .txt files only you can read.
- **"Load Muya channel" box in New Agent.** Claude sessions no longer load Muya's channel (`--dangerously-load-development-channels`) automatically; tick the box when you want messages from other sessions and paired Macs to arrive inside that session's chat. It is off by default, so a new agent starts as plain `claude --dangerously-skip-permissions`. A session started with the box ticked keeps it when it's resumed or duplicated.

### Changed
- **Settings switches apply on Save.** Open at login, Resume Claude sessions and Auto-allow now light up Save when you change them and take effect when you press it, like the log settings.

### Fixed
- **"Settings file not found" when starting or resuming Claude after Muya had been open for days.** macOS clears old files from the temporary folder Muya's status settings live in; Muya kept pointing new sessions at the deleted file and Claude refused to start. Muya now checks the file before every launch and recreates it if it's gone.
- **The third approval button says what it really does.** It used to read "Always allow this session" even when Claude's option saves a rule for the whole project (e.g. "don't ask again for: curl *"). It now reads "Don't ask again (this project)" or "Allow all this session" to match Claude's option, with the full text on hover, and is hidden when the prompt has no such option.

## [4.0.15] - 2026-10-08

### Changed
- **Split now clones the terminal on screen, and a split is a group in the agent list.**
  Split (or ⌘⇧D) opens a copy of the selected terminal next to it: a shell opens in the
  same folder, an SSH tab connects to the same server, and a running Claude session is
  **forked** — the new pane continues the same conversation as a separate branch. The
  terminals of a split are listed together under SPLITS as one row you can expand or
  collapse; picking any of them shows the whole split, a terminal outside a split shows
  alone. Closing a pane takes it out of the group (it keeps running); a group of one ends.

### Fixed
- **Showing a split no longer leaves the keyboard in the wrong pane** — only the selected
  terminal takes it.

### Security
- **The bridge never listens on all interfaces, whatever address is given.** Besides
  `0.0.0.0` and `::`, the IPv4-in-IPv6 form `[::ffff:0.0.0.0]`, the broadcast address and
  multicast addresses are now refused, and every listener binds the checked address only.

## [4.0.14] - 2026-10-08

### Added
- **Split the Control terminal in place — up to 8 panes.** A new Split button in the session
  header (or ⌘⇧D) adds a pane next to the current terminal without leaving for the Grid
  screen; the agent list, header, chat box and inspector stay. Each new pane shows the next
  agent that isn't on screen (or an empty pane to fill from the agent list). Click a pane to
  work in it; picking an agent in the list puts it in the selected pane; × closes a pane and
  the agent keeps running. Layout adapts: 2 side by side, 4 as 2×2, up to 4×2 for 8. The
  split is remembered across restarts. ⌘D still sends Ctrl+D to the terminal.

### Fixed
- **Terminals stopped taking keys after searching in an open file.** Pressing ⌘F in a file
  left the editor's search box in the page, and Muya mistook it for an open dialog: back in
  Control, no terminal accepted typing — not even after clicking it — until the file was
  closed. Only Muya's own windows that are actually on screen now hold the keyboard.

## [4.0.13] - 2026-10-07

### Changed
- **Messages from another Mac (bridge) and from other sessions no longer need you to press
  Enter.** Claude sessions Muya starts (new agent, resume, restored tabs) now receive them
  as Claude Code channel events: the message appears in the session and Claude answers on
  its own — nothing is typed into the prompt, so whatever you are typing stays as it is.
  Muya confirms Claude Code's one-time "development channels" question for its own channel.
  Needs Claude Code 2.1.234 or newer.

### Fixed
- Sessions started outside Muya (or with an older Claude Code) still get the message typed
  into their terminal, and it is now sent — no Enter needed there either.

## [4.0.12] - 2026-10-07

### Added
- **Agents can now add servers that sit behind CyberArk PSMP.** An agent picks one of
  the PSMP profiles you set up (by name) and gives only the target address and target
  account — Muya adds the vault user and PSMP address from your profile. Before, an
  agent could only add direct servers, so PSMP servers it added never connected.
- **Agents can fix the servers they added themselves** — wrong account, wrong address,
  or direct instead of PSMP. Servers you set up are still off-limits to agents, and
  agents still cannot create or change PSMP profiles.
- Agents can list your PSMP profiles (name and address only; never the vault user).

## [4.0.11] - 2026-10-06

### Fixed
- **The SSH page no longer says "unlocked" after the password store has locked itself.**
  The 15-minute idle lock only refreshed the Password Store tab, so on Servers or
  CyberArk (or with the page in the background) the page kept showing an unlocked
  store while agents were already told it was locked. The whole page now follows
  the lock, and it also re-checks on every tab switch and when Muya comes back to
  the front.

### Changed
- **The SSH page now matches the rest of Muya.** Same colors in light and dark, the
  neutral main button instead of purple, Settings-style field labels, matching
  fields and dropdowns, and quiet icon buttons for edit/delete/copy/reveal.

## [4.0.10] - 2026-10-05

### Added
- **Tighter (or looser) terminal text.** The terminal appearance menu (the text-size button at
  the bottom right of the window) now has **Line spacing** (1.0–2.0) and **Letter spacing** (0–4 px)
  next to font size. Changes apply to every open terminal at once and are remembered.
  The default line spacing stays 1.6; try 1.2 for denser Claude tables and lists.

## [4.0.9] - 2026-10-04

### Added
- **Find any file on your Mac from ⌘K.** Type two or more letters and an "On this Mac"
  list shows matching files (Spotlight, by name, like Finder's search). Files in
  your workspaces come first. Pick one and it opens in Muya.
- **⌘O — File → Open…** opens the macOS file picker; the chosen files open in Muya.
- **⌘⇧T — File → Reopen Closed Tab** brings back what you closed last, newest first:
  a Claude tab rejoins its own conversation, an SSH tab reconnects, a terminal
  reopens in its folder and a file reopens in its viewer.

## [4.0.8] - 2026-10-04

### Added
- **Open Muya at login** (Settings → Startup): Muya starts by itself when you log in.
- **Resume Claude sessions on launch** (Settings → Startup): Claude tabs from last
  time pick up their own conversations at startup without a click. If there are
  none, a new Claude session opens in your workspace.

## [4.0.7] - 2026-10-03

### Added
- **Claude-to-Claude bridge between two Macs.** Claude sessions on two machines can
  now pair and message each other through new `muya-mcp` tools (`bridge_invite`,
  `bridge_connect`, `bridge_confirm`, `bridge_send`, `bridge_peers`, `bridge_revoke`,
  `bridge_listen`). Traffic is encrypted and both machines verify each other (mTLS).
  Pairing uses a one-time 8-digit PIN, and each side must type in the 6-character
  code shown on the other machine, so a wrong PIN or an eavesdropper can't pair.
  Incoming messages are typed into the paired Claude session, marked as untrusted
  remote data. Restart your Claude sessions to see the new tools.

### Changed
- Messages from the other machine are limited to 4 KB each and 10 per minute, and
  can't run commands or send files.
- Revoking a paired machine takes effect immediately, turning the bridge off frees its
  port, and an unused pairing window closes when its PIN expires.

### Removed
- The Chat page. Its job is now done by the bridge tools above.

## [4.0.6] - 2026-10-02

### Added
- **Notifications in the bell.** When an agent finishes or starts waiting for your
  input, a message bubble pops up under the bell and the event is kept in the bell's
  list (across restarts) until you dismiss it or press **Clear all**. Click one to
  jump to that agent, even in another workspace.
- **Collapsible session header.** The bar with the agent name, Compact, Split to grid
  and Stop folds into a slim row with the arrow on its left; the slim row keeps
  Compact, Split to grid and Stop as icon buttons. Muya remembers your choice.

### Fixed
- A folder picked with right-click **Select workspace** in Files now stays in the
  Workspace menu, so you can switch back to it later.

## [4.0.5] - 2026-10-02

### Added
- **Workspaces scope what you see.** Pick a workspace at the top and the agent list,
  the grid, ⌘K and the bell show only that workspace's terminals and agents. Terminals
  in other workspaces keep running — nothing is closed — and come back when you pick
  their workspace. New terminals (⌘T) and agents open in the picked workspace.
- The workspace menu has **All workspaces** and shows how many agents each workspace
  has and how many are waiting, so you still see where you are needed.
- The grid header has the same Workspace picker.
- Right-click a folder at the top of the file tree → **Select workspace**.

### Changed
- The workspace changes only when you pick one. Clicking a folder in the file tree, or
  a session opening in another workspace, no longer switches it (the session runs in
  its own workspace).

## [4.0.4] - 2026-10-02

### Fixed
- **Terminal no longer goes blank after visiting Files.** Opening a file in Files and
  going back to Control left the agent's terminal empty (the agent kept running, it just
  wasn't drawn). It now shows again right away.

### Security
- Updated a Tauri dependency (quick-xml, via plist) with a high-severity advisory, and
  event-listener (unsound code). `cargo audit` and `npm audit` now report no
  vulnerabilities.
- Sessions content search only reads conversation files under `~/.claude/projects`;
  a path from outside (or one escaping with `..` or a symlink) is refused.
- Images and PDFs are capped at 100 MB, enforced while reading.

### Added
- **Settings › Open-source licenses** opens the license notices of the 468 open-source
  packages Muya ships with (now bundled in the app).

## [4.0.3] - 2026-10-01

### Added
- **Files.** A new **Files** item in the left rail (under Control) lists every file you
  have open, like the agents list: kind icon, folder, a dot for unsaved changes, × (or
  middle-click) to close. The selected file opens in the middle; the file tree stays
  below the list. Files no longer disappear when you open another one or switch to an
  agent — up to 30 stay open — and they come back after a restart (deleted ones are
  skipped). ⌘W closes the file in Files and the agent in Control.
- **PDFs and images actually show.** PDFs used to be a blank white box; every page now
  renders inside Muya, with a page counter and zoom (−, fit, +). Images (PNG, JPG, GIF,
  WebP, SVG, ICO, BMP) open reliably — also from hidden folders — with their size and a
  Fit / 100% toggle.
- **Sessions search filters.** Narrow the Sessions list instead of matching everything:
  `session=muya` (the session's name), `include=v4.1` (inside the conversation),
  `path=`, `branch=`, `id=`. Combine them — `session=muya include=v4.1` searches only
  the muya sessions for "v4.1". Plain words work as before, and a line under the box
  says what is being filtered.
- Past sessions show their own name (your `/rename`, or Claude's title) instead of just
  the folder name.

### Fixed
- **Double-clicking the title bar** zooms the window (or minimizes / does nothing, as
  set in System Settings › Desktop & Dock) from anywhere on the bar that isn't a
  button. It used to select the text under the pointer instead. The bar's text is no
  longer selectable.

## [4.0.2] - 2026-10-01

### Added
- **Pin agents.** Right-click an agent and choose **Pin** to keep it in a **PINNED**
  group at the top of the agents list; **Unpin** puts it back. Pins are remembered.

### Fixed
- **Full color in terminal apps.** Terminals now tell programs they support 24-bit
  color, so Claude Code, opencode and other full-screen tools use their real palette
  instead of a coarse 256-color approximation.
- The turn-progress strip under the terminal no longer shows while the message box is
  hidden.

## [4.0.1] - 2026-10-01

Each kind of session gets its own icon, you can change how terminals look, and Muya
uses noticeably less CPU while you work.

### Added
- **Terminal font size and colors.** A new **Aa** button in the bottom bar sets the
  terminal font size (also ⌘+ / ⌘− / ⌘0 inside a terminal) and the color scheme:
  Muya (follows the app theme), Dracula, Nord, One Dark, Tokyo Night, Gruvbox Dark,
  Solarized Dark, Solarized Light or GitHub Light. It applies to every terminal at
  once, live, without restarting anything, and is remembered.
- **Session icons.** Claude Code, opencode, plain terminal and SSH sessions each have
  their own icon in the agents list, the grid and the session header (which now also
  says which kind it is, e.g. "Claude Code · ~/project · main").

### Changed
- **Much lower CPU use while the window is open.** Muya listed opencode sessions
  every few seconds, and each listing cost about half a second of CPU — around 13% of
  a core in total. The list is now reused for 20 seconds.
- The app no longer redraws everything every 2.5 s to update the CPU/RAM readout, or
  several times a second while a Claude agent is working.
- Fewer background wake-ups while idle; large terminal output is read in bigger
  chunks.
- The app is about a third smaller (26 MB → 17 MB).
- The header shows "—" instead of "0 MB" until the first CPU/RAM reading arrives.

### Fixed
- The optional debug log (Settings) no longer grows without limit: it rolls over at
  5 MB.

## [4.0.0] - 2026-09-30

A new look, and a round of security fixes. Muya's main screens were redesigned from
scratch; everything you could do before is still there.

### Added
- **Redesigned Control and Grid screens.** An agents list grouped by what needs you
  (waiting / working / idle), a session header with Compact, Split to grid and Stop,
  a message box under the terminal, and an inspector with the session's changed files
  and activity. Light and dark themes, English UI.
- **Hide and resize the side panels.** Buttons in the top bar (⌘B / ⌥⌘B) hide the
  agents list or the inspector; drag their edge to resize, double-click to reset.
- **Files under the agents list** — a collapsible file tree that fills the panel,
  with its filter in the header. Empty? It offers "Add workspace…".
- **Sessions in the left rail**, under Control.
- **Grid: a clear way back** — "Exit grid", Esc, or Control in the rail.
- **"/ Commands"** lists everything "/" can do in Claude Code or opencode, including
  your own commands and skills; pick one to insert it.
- **Claude status fields in the bottom bar.** Pick any of Claude Code's status-line
  fields (model, context, cost, duration, rate limits, cache, PR, …) with the "+" next
  to the version; they move to a second line only when they don't fit. Your own
  Claude status line keeps working as before.
- **Chat icon in the bottom bar** shows or hides the message box.
- **Rename any session in place** — double-click its name in the list, the header or
  a grid panel; right-click a session for its actions.
- **New agent and Settings dialogs rebuilt**: agent type, workspace, permission mode,
  branch, prompt and files, with the exact command under Advanced.

### Fixed
- Open files now reflect changes made by Claude or another editor within a second.
- Typing into the terminal works again after switching pages or opening a document.
- The file tree's right-click menu no longer blinks or eats the first click.
- SSH tools keep working when macOS runs Muya from a temporary copy (App Translocation),
  and a second Muya window no longer breaks the running one.
- A restored Claude session resumes in the folder it ran in.
- The inspector's Changes list shows repo-relative paths and opens the right file.

### Security
- **Fixed a local code-execution hole:** an agent-added SSH server whose name started
  with "-" could pass options to ssh (e.g. ProxyCommand). Such names are rejected and
  ssh/scp can no longer read the destination as an option.
- Links in a rendered Markdown file can no longer navigate the app away; web links open
  in your browser.
- Updated h2, rustls, anyhow and DOMPurify to patched versions; private files (status
  data, debug log) are created readable by you only.

## [0.3.0] - 2026-09-23

### Added
- **opencode runs alongside Claude.** Muya is no longer Claude-only: open an
  opencode terminal from **+ New Agent**, see its sessions in the same list, and
  let a Claude agent open an opencode session and message it over MCP — the two
  working side by side in the split view, which already existed.
  - New terminals: an **opencode** preset next to the Claude ones.
  - Sessions: opencode sessions appear in the list, badged, with their working
    directory and branch, and open with opencode's own resume flag.
  - Resources: MCP servers registered with opencode are listed and badged, so
    you can see at a glance which of the two configs a server is missing from.
  - muya-mcp registers itself with opencode as well as Claude, automatically.
  - Tab icons tell the two agents apart.

### Note
The two CLIs take different flags for the same things — auto-approve, resume,
and where a prompt goes — so each gets its own command, never a shared one with
a swapped word.

## [0.2.51] - 2026-09-18

### Fixed
- **Finished terminals no longer hold their PTY open.** When a shell ended on its
  own — an `exit`, an SSH disconnect, a command running to completion — the tab
  showed as ended but the session was never released, so open PTY descriptors
  piled up for as long as the app ran. Only closing the tab by hand freed one.
- **Session search no longer crashes on Turkish text.** Searching a transcript
  containing characters like İ could panic the background search, because the
  match position was found in a lowercased copy and then applied to the original
  text — and lowercasing does not preserve byte lengths, so the position landed
  mid-character. The same file crashed the search roughly once an hour.
- **Esc in fullscreen works as intended again.** The two-press guard needed a
  window permission the app never granted, so a single Esc always left
  fullscreen and every press wrote an error to the log. That error was the bulk
  of the log file.

## [0.2.50] - 2026-09-17

### Fixed
- A PSMP jump-server profile with a bad Vault User is now refused when you save
  it, with a message saying what is wrong. The connect address is assembled from
  these fields in order, so a stray `@` inside one of them silently pushes
  everything after it into the wrong slot — SSH then dials an address nobody
  typed and the login fails for no visible reason, while the profile still looks
  correct on screen. Only emptiness was checked before.

## [0.2.49] - 2026-08-30

### Fixed
- The **Grant access** button no longer looks dead. Pressing it now always says
  what happened: that access was granted, or that macOS refused to ask because
  the question was already answered once — in which case only System Settings can
  change it, and the button to get there is right next to the explanation.
- **Open Settings** brings System Settings to the front. It was opening behind
  the Muya window, so pressing it looked like nothing happened at all.

## [0.2.48] - 2026-08-30

### Fixed
- **Muya no longer asks for file permission on every single launch.** If you
  opened Muya straight out of the downloaded zip, macOS was running it from a
  temporary read-only copy whose location changes each time — so every
  permission you granted was filed against a copy that no longer existed, and
  you were asked again the next launch, forever. It also stopped Muya updating
  itself. Muya now detects this and tells you the one thing that fixes it: move
  it to your Applications folder. Grant permission once there and it sticks.
- The fix survives updates. An update replaces the app bundle, and a replaced
  bundle can come back marked as downloaded — which would put the app right back
  into the temporary-copy state on its next launch and reset your permission
  again. Muya now clears that mark from itself on every launch, so an update
  cannot undo the fix.
- File access is now requested by a button that explains what it is for, instead
  of a bare macOS prompt appearing on its own. If access was previously refused,
  Muya can open the Privacy & Security settings for you — macOS never re-asks on
  its own once you have answered.

### Added
- **An installer package.** `Muya-<version>-arm64.pkg` is now the recommended
  download: it installs into /Applications, so the app is never opened from a
  temporary copy and the file permission you grant is the last one you are asked
  for. Signed, notarized and stapled like the app itself. The `.zip` remains for
  anyone who prefers it.

### Changed
- The download instructions now say to move Muya into Applications before
  opening it, and why that matters.

## [0.2.47] - 2026-08-30

### Fixed
- The macOS permission popup asking for access to your Documents folder no longer
  appears on its own. Muya was scanning `~/Documents` at every startup looking for
  an Obsidian vault, which made macOS ask a question you never asked for — and a
  popup you dismiss instead of answering is not recorded as a decision, so it came
  back on the next launch, and the next. The startup scan now stays out of
  Documents, Desktop, Downloads and Library entirely. A vault living in one of
  those still works; you pick it once in the vault panel.
- A folder macOS blocks is no longer reported as "not a directory". Muya now says
  access was denied and where to turn it back on, and can open the Privacy &
  Security settings pane for you — necessary because once you answer "Don't Allow",
  macOS never asks again on its own.

## [0.2.46] - 2026-08-28

### Fixed
- **The file tree no longer shakes, and the right-click menu stays still.** Every filesystem change made each open folder briefly add and remove a "…" line while it reloaded — and with agents writing files that happened many times a second, so the rows kept jumping and the menu looked like it was vibrating. Refreshing is now silent; the "…" only appears the first time a folder is opened. The tree also stops reloading entirely while a right-click menu is open, so the item you clicked can't move out from under you.


## [0.2.45] - 2026-08-28

### Fixed
- **The "wants to access data from other apps" permission popup should stop appearing.** Muya looks for an Obsidian vault in a few folders, and was told to skip the protected ones — but it checked the folder's name only *after* asking the system about it, and that question is itself what makes macOS raise the prompt. The check now happens first, and applies at every depth (it was missing entirely one level down).
- **High CPU in the window process.** The guard that stops macOS autocorrect from rewriting what you type was watching the whole page for changes — including terminal output, which changes constantly. It now acts only when you focus a field, which is the only moment autocorrect can affect anything.


## [0.2.44] - 2026-08-26

### Fixed
- **Opening some files turned the whole app into a blank window.** The editor built its internal id straight from the filename, and a filename containing a colon made it fail — which on macOS is common, because a name shown as `Report 2026/08.csv` in Finder is stored on disk with a colon. Filenames are now escaped, and the fix also stops two same-named files in different folders from sharing one undo history.
- **A failing file viewer can no longer take the whole app down with it.** Previously any error while displaying a file unmounted everything, leaving a black window with no message. Now only that tab shows the problem — with the actual error text — the rest of Muya keeps working, and the failure is written to the app log so it can be diagnosed.


## [0.2.43] - 2026-08-26

### Fixed
- **Clicking a restored terminal tab did nothing instead of resuming its Claude conversation.** Whether a tab could be resumed was decided by a flag that means "Claude is running here right now" — which is false for every tab waiting to be resumed. While the previous release's session bug was active, that flag also got saved as false onto every tab, so restore stayed broken even after the underlying bug was fixed. A tab is now resumable whenever it remembers which conversation it held, which is the fact that actually matters.


## [0.2.42] - 2026-08-26

### Fixed
- **Claude sessions lost their ✨ icon and the Sessions tab went empty.** If more than one `claude` was installed, Muya could bind to an older one that doesn't support the command it needs, and then quietly showed nothing. It now checks that a `claude` can actually answer before using it, instead of trusting the first one it finds.

### Removed
- **The marketplace now offers only Muya's own plugin.** The bundled personal skill/agent collection was pulled: much of it referenced tools and files that only exist on the author's machine, so on anyone else's it wouldn't fail loudly — it would just quietly do the wrong thing. Every installed skill also costs tokens in every session, so shipping unused ones was a standing tax.

## [0.2.41] - 2026-08-25

### Fixed
- **"Install" on the Muya plugin card failed with "claude CLI not found on PATH".** When Muya is launched from Finder or the Dock, macOS gives it a bare-minimum PATH that doesn't include where `claude` is usually installed, so the button could never find it. It now looks in the same places the rest of the app already did (`~/.local/bin`, Homebrew, `/usr/local/bin`).

## [0.2.40] - 2026-08-25

### Added
- **One-click install of Muya's own Claude Code plugin**, pinned to the top of the Marketplace tab — sets up the marketplace and installs the `muya-mcp` skill for you. Safe to press again if it's already installed.
- **More plugins in Muya's marketplace.** Alongside `muya-mcp`, you can now install `staunch-skills` (23 workflow skills) and `staunch-agents` (20 subagents). Each is separate and opt-in, so you only pay the context cost of what you actually want.

### Fixed
- **Search in Sessions and Resources returned wrong or empty results.** Live sessions couldn't be found by their ID even though the search box said you could, and any stray space around your search text silently broke every Resources/MCP search.
- **macOS autocorrect was rewriting what you typed.** Hostnames, paths, branch names and commands are no longer "corrected" behind your back — autocorrect, autocapitalize and spellcheck are now off in every field, including ones that appear later in dialogs.

## [0.2.39] - 2026-08-22

### Added
- **Agents can now close the sessions they opened.** The counterpart to last release's "open a session" — an agent can tidy up after itself. It can only close sessions it opened itself; your own session and any tab you opened by hand are off limits.
- **Agents can answer a prompt another session is stuck on** — a permission dialog, a yes/no question. The session list now shows *what* a waiting session is waiting for, so an agent can spot it and type the answer in.
- **A `muya-mcp` skill you can install into Claude Code**, teaching agents how to use Muya's tools well. Install with `/plugin marketplace add st4unch/muya` then `/plugin install muya-mcp`.

### Fixed
- **A newly opened session no longer gets stuck** on Claude's "is this folder trusted?" screen when it starts in a folder it hasn't seen before — it's accepted automatically for folders you've opened in Muya.
- Corrected two README links that still pointed at the old repository name.

## [0.2.38] - 2026-08-21

### Added
- **The MCP agent can open a new local Claude session in Muya for you.** It runs `claude --dangerously-skip-permissions --name <name>`, can be handed a first message right away, and can be messaged again afterwards by that name — no approval prompt needed for the first message.

### Fixed
- **The Branch screen's "WIP" list was always empty.** It only recognized branch names like `feature/...`/`fix/...`; now any branch checked out in an active worktree counts as WIP too, whatever it's named.
- **The Branch/Queue list became unreachable once it grew past the visible area** — there was no way to scroll down to the rest of it. Added scrolling, plus a scrollbar you can actually see (macOS hides the default one until you're mid-scroll).

## [0.2.37] - 2026-08-19

### Added
- **Unlock the Password Store with Touch ID.** Turn it on once (Password Store → Enable Touch ID) and unlock with your fingerprint — or your Mac's login password if Touch ID isn't available — instead of typing the master password every time. The master password still works as a fallback at all times.
- **The vault locks itself when Muya has been idle.** After 15 minutes without any activity anywhere in the app, an unlocked Password Store locks automatically — you unlock it again with Touch ID or the master password when you're back.

### Fixed
- **Auto-lock now updates the Password Store screen immediately**, instead of it silently showing "Unlocked" (with any password you'd revealed still on screen) until you happened to do something that refreshed it.
- **Stored passwords/tokens/keys are wiped from memory when the vault locks**, not just left for the operating system to eventually overwrite. (Previously only the master unlock key was cleared this way — each individual secret now is too.)

## [0.2.36] - 2026-08-18

### Added
- **Images and PDFs now actually open.** Clicking a `.png`/`.jpg`/`.svg`/… or a `.pdf` shows the real thing in its own tab, instead of an error (the editor could only read text). Any other binary file you click now offers an "Open in default app" button instead of an error.
- **Persistent SSH sessions clean up after themselves.** A session an agent opens and forgets to close (crash, context reset) is now automatically closed after 30 minutes of inactivity, instead of staying open for the life of the app.

### Fixed
- **Editor tabs now pick up external changes reliably.** A file opened via "Open With Muya", or by clicking a path in a terminal, wasn't being watched for changes — an outside edit (an agent, another app) never showed up in the tab. It's watched now, without widening what agents can read via `ssh_scp` or adding clutter to the sidebar.
- **One long-running SSH session command no longer blocks every other session.** A command in one persistent SSH session held a lock that blocked opening, running, or closing any other session — and the idle cleanup above — for as long as it ran (up to 2 minutes). Sessions now run independently.

### Fixed
- **Copy now actually works everywhere.** Copying a password/key/token — or a file path, session id, or chat PIN — could fail with "the request is not allowed" because the browser clipboard API doesn't work reliably inside Muya's window. Every Copy button now goes through the OS clipboard directly.

### Added
- **Search the Password Store and Servers.** A search box filters by label, username, group, host, tag, or note; matching groups stay expanded even if you'd collapsed them.
- **Import any credential, not just SSH keys.** "Import credential" reads a password, token, API key, or SSH key from a file straight into the vault — the existing "Import SSH key" still works as before. (Per-item export already existed — the download icon on each entry.)

### Added
- **Group your credentials and servers.** Both the Password Store and Servers now let you put each entry in a group (type a new one or pick an existing one). Each group is its own card you can collapse or expand, and it remembers what you had open.

### Changed
- **Editing happens where the entry is.** Clicking edit on a credential or a server now turns that entry into the form in place, instead of opening a form at the bottom of the list and making you scroll back. Adding a new one opens at the top.
- **The vault uses the whole window.** The SSH pages are no longer squeezed into a narrow centre column — on a wide screen entries lay out in two or three columns.

### Fixed
- **Clearer SSH tool guidance for agents.** `ssh_run` is now described as the default (one command, or several with `commands: []`), `ssh_session_*` as the choice when commands must share state, and `ssh_send` as driving the terminal a human is watching — so an agent picks the right one instead of guessing between them.

### Added
- **Talk to your other sessions by name.** Say "send the latest status to the password-hardening session" and Claude finds the right one: new `list_sessions` (the running sessions with the names you gave them), `send_to_session` (Muya resolves the name — if several match it asks you rather than guessing — and the message goes out stamped with the sending session), and `read_session` (read what another session has been doing, read-only, without messaging or interrupting it). Works the same whether you have 2 sessions or 10.

## [0.2.32] - 2026-08-07

### Fixed
- **Really stops the repeated "access data from other apps" prompt.** The Obsidian-vault auto-scan still walked into `~/Library` (and `~/Pictures`/`~/Music`/`~/Movies`) two levels deep looking for vaults, and just reaching into `~/Library/Containers` etc. re-fires that macOS privacy prompt. Auto-detection now skips those protected home folders entirely (a vault there is selected explicitly). The 0.2.29 fix only covered the cloud folders; this covers the local ones.

### Added
- **Persistent agent SSH sessions — one login for many commands (`ssh_session_*`).** An agent can open ONE session to a PSMP server (paying the OTP/push just once), run many commands inside it, and close it — with shell state (cd, env, sudo) preserved between commands. This is the real fix for "PSMP asks for OTP on every command": since PSMP won't let one connection be reused across separate calls, the agent now keeps a single session open and runs everything in it. New tools: `ssh_session_open`, `ssh_session_exec`, `ssh_session_close`.

## [0.2.30] - 2026-08-07

### Added
- **Run many SSH commands in one call (`commands: []`).** `ssh_run` now accepts a list of commands that run over ONE connection, returning a separate result (with its own exit code) for each. This is the fast, reliable way to run a batch against PSMP servers — far fewer connections, no multiplexing.

### Fixed
- **PSMP no longer breaks after the first command.** Connection reuse (ControlMaster) is now off for PSMP servers, which proved to reject reused connections ("Invalid session state") and — worse — left a live master that locked the alias until it was killed by hand. PSMP now uses a fresh, reliable connection per command; direct SSH servers keep reuse. Stale reuse sockets are also swept on launch.
- **SSH reuse diagnostics now land in the debug log you actually watch.** The `[ssh-cm]` lines were going to the app system log; they now write to the same `~/.claude/muya-debug.log` as the `ssh connect:` / `ssh_scp:` audit lines (Settings → debug logging). No behavior change — just the right file.

## [0.2.29] - 2026-08-07

### Fixed
- **Stops the repeated "Muya wants to access data from other apps" prompt.** Obsidian-vault auto-detection was scanning `~/Library/CloudStorage` (OneDrive/Drive/Dropbox) and iCloud on every vault status check, and macOS gates those with that prompt — so it kept reappearing. Auto-detection now stays out of those cloud locations; a vault that lives there can still be selected explicitly (vault config panel or `OBSIDIAN_VAULT_PATH`).

### Changed
- **SSH connection-reuse diagnostics.** Connection reuse (0.2.28) stays on for PSMP servers, and Muya now logs the reuse state around every `ssh_run` — whether a shared master already existed, the exit code, timing, and whether a failure matches the PSMP "invalid session state" signature. This is to pinpoint exactly when/why a reused PSMP connection goes stale so it can be solved properly (look for `[ssh-cm]` lines in the log).

## [0.2.28] - 2026-08-07

### Added
- **Agents reuse one SSH connection instead of reconnecting every command.** Muya now turns on SSH connection multiplexing (ControlMaster), so the first `ssh_run` to a server opens the connection and pays the login/OTP once, and every command after that reuses it — near-instant, no repeated reconnect. Works for both `ssh_run` and interactive `ssh_open` to the same server. (CyberArk PSMP documents this for password auth; verify once against your PSMP that a second command comes back without a new OTP.)

### Added
- **Agents can type into an open SSH terminal (`ssh_send`).** After `ssh_open` hands back a session id, an agent can send keystrokes/commands into that same terminal — for interactive follow-ups `ssh_run` can't do (a prompt, a TUI, a multi-step flow). It can only write to a session it opened, while the tab is open, and the keystrokes are never logged.
- **Agents can put a plan on the Kanban (`track_plan`).** When an agent creates or finishes a PRD/plan it can publish it to Muya's Kanban with a title and status, and it shows up as a card in your board automatically.
- **Active sessions show a "working" pulse.** A running Claude session's tab icon pulses while it's actually working and goes still the moment it's idle or waiting — so you can tell at a glance who's busy without it animating constantly.

### Fixed
- **Searching inside conversations now actually works.** The Sessions search reads the exact transcript path each row already knows (instead of re-deriving it, which missed some projects) and no longer skips large sessions — long marathon transcripts (40 MB+) are streamed and searched instead of being silently dropped by a size cap.
- **Fewer repeated macOS folder-permission prompts.** Muya now declares why it reads your Desktop/Documents/Downloads, so macOS can remember your choice instead of asking again. (If prompts persist, granting Muya Full Disk Access once also resolves it.)

### Changed
- **Clearer `ssh_run` vs `ssh_open` for agents.** `ssh_run` is the agent's primary way to run a remote command and get output back; `ssh_open` (plus the new `ssh_send`) is for driving an interactive terminal a human watches — e.g. a 2FA/PSMP login.

### Added
- **Drag files into Muya to open them.** Drop a file onto the window and it opens in the editor; drop a folder and it's added as a workspace. A "Drop to open" hint appears while you drag.
- **New File / New Folder from the tree.** Right-click any folder (or file) in the left sidebar to create a file or folder right there — it opens immediately.
- **More file types open in Muya.** Finder's "Open With → Muya" and the editor now cover `.pem`, `.key`, `.crt`, `.cer`, `.conf`, `.cfg`, `.ini`, `.properties`, `.sql`, `.lock`, `Dockerfile`, and `.gitignore`.

### Changed
- **The SSH MCP is now named `muya-mcp`** (was `muya-ssh`); the old entry is removed automatically on launch. Your saved servers and secrets are untouched. Agents should reconnect to pick up the new name.

### Fixed
- **The file tree now refreshes when files change outside Muya.** Adding a file to a folder from Finder (or another app) while Muya was busy could leave the tree stale; it now always catches up.

### Added
- **Search inside your conversations, and export them.** The Sessions search now also
  looks INSIDE each session's transcript — type a word from the conversation (not just
  the name or path) and the matching sessions surface with a snippet of the match. And
  every session (live or past) has an **Export .md** button that saves the whole
  conversation as a readable Markdown file.

### Fixed
- **A name you give a session shows up right away.** After you name/rename a session it
  now appears in the Sessions list live, instead of only after a manual refresh. Claude's
  auto-generated "<project>-N" placeholder still doesn't override a nicer name.

## [0.2.23] - 2026-08-06

### Fixed
- **`ssh_run` / `ssh_scp` actually return `stderr` now.** 0.2.22 added stderr to the
  backend, but the MCP layer that hands the result to the agent was rebuilding the
  response with a fixed set of fields and silently dropping stderr — so it never
  reached the caller. Both the structured result and the readable text now include it,
  so a failed transfer finally shows its real error.

## [0.2.22] - 2026-08-06

### Added
- **`ssh_run` / `ssh_scp` now return `stderr`.** They used to return only an exit code,
  so a failed transfer was undiagnosable. The real error message is now included — so a
  server-side block (e.g. a CyberArk PSMP policy that permits uploads but blocks
  downloads) can be told apart from a genuine transfer error. (The `-O` legacy-protocol
  fix in 0.2.21 made PSMP *uploads* work; a still-failing download now shows why.)

## [0.2.21] - 2026-08-06

### Fixed
- **`ssh_scp` through CyberArk PSMP forces the legacy transfer protocol.** File
  transfers to a PSMP-fronted server failed (exit 255 / timeout / exit 1) while
  `ssh_run` worked. The cause was the transfer protocol, not auth: modern OpenSSH's
  `scp` uses the SFTP subsystem by default, which CyberArk PSMP doesn't proxy (it
  proxies the classic scp channel — the same one `ssh_run` uses). Muya now runs `scp`
  with the original protocol (`-O`) for PSMP servers. Direct (non-PSMP) transfers are
  unchanged. (End-to-end confirmation against a live PSMP is pending an operator re-test.)

## [0.2.20] - 2026-08-06

### Fixed
- **CPU spikes / stutter while editing are gone.** Two background checks (branch list
  and cross-worktree collisions) were re-running their `git` subprocesses on every file
  change and every 5 seconds — a subprocess storm that pushed CPU to ~20% and made the
  UI stutter during active work. They now refresh at most every 20s (not on every file
  change) and run off the shared worker pool, so file edits stay smooth.
- **The Kanban shows PRDs created by agents.** Agents run in git worktrees and drop
  their PRDs there, but the board only scanned your manually-added workspace folders —
  so an agent-created PRD was invisible. The board now scans every known project root
  (workspaces + worktrees + live agent working dirs) and de-duplicates, so every PRD
  shows up once.

## [0.2.19] - 2026-08-05

### Changed
- **SSH password handling is now deterministic (fixes PSMP `ssh_scp` + flaky `ssh_run`).**
  Muya used to type the password into the terminal when it spotted a "password:" prompt —
  a timing race that made `ssh_scp` fail against CyberArk PSMP (hang/timeout or "Permission
  denied") and made `ssh_run` fail intermittently (~1 in 3). Muya now hands the password to
  ssh/scp through OpenSSH's own askpass channel, so there's no prompt-timing guesswork — it
  either has the password ready or it doesn't. A PSMP 2FA/OTP challenge is still refused
  (the password is never sent to a one-time-code field). The password is streamed over a
  private in-memory pipe — never written to disk, never in the process's arguments,
  environment, or logs. (End-to-end confirmation against a live PSMP is still pending an
  operator re-test; verified 15/15 deterministic against a test SSH server.)

## [0.2.18] - 2026-08-05

### Fixed
- **`ssh_scp` now authenticates against CyberArk PSMP.** File transfers to a PSMP-fronted
  server were failing with "Permission denied (publickey,keyboard-interactive)" (exit 255):
  scp tried public-key auth first and the PSMP proxy closed the connection before the
  "Vault Password:" prompt appeared, so Muya never got to inject the password. scp now
  disables public-key auth whenever Muya will inject a stored/CyberArk credential (matching
  what `ssh_run` already did), so it reaches the password prompt. (End-to-end confirmation
  against a live PSMP is pending an operator re-test.)

## [0.2.17] - 2026-08-05

### Added
- **Agents can transfer files over SCP (`ssh_scp`).** A Claude agent can now upload or
  download a file to/from any SSH server you've allowed it to use (including PSMP), by
  server alias — Muya injects the credential, the agent never sees it. Guardrails: the
  local file path is confined to your **workspace folders** (the agent can't read
  `~/.ssh` or write outside a workspace), the agent can't pass risky scp flags (`-o`,
  `-i`, …), and a PSMP 2FA/OTP challenge is refused rather than guessed. PSMP profiles
  gain an optional **SCP options** field for any `-o` your environment requires.

### Note
- Verified end-to-end against a live SSH server (upload + download); confirmation against
  a real CyberArk PSMP transfer is still pending an operator test.

## [0.2.16] - 2026-08-04

### Fixed
- **Opening a terminal, connecting SSH, and the chat view are responsive again.** A
  previous change mounted every side panel (Sessions, Resources, Queue, PRD, SSH, Chat)
  at startup, so they all fetched at once and competed for the UI thread — slowing
  terminal open / SSH connect and making the chat load late. Panels now load the first
  time you open them and stay put afterward, so startup is light again.
- **Session tabs keep their own name.** Tabs no longer get relabeled with Claude's
  auto-generated "<project>-N" session name (which looked like just the project name);
  a tab keeps the name it was opened with.

## [0.2.15] - 2026-08-04

### Fixed
- **File tree and file opening are fast again.** Listing a folder or opening a file
  could take ~10 seconds: background polls (git status, and the Claude-session probes)
  were spawning subprocesses that tied up the shared worker pool, so the quick file
  reads had to wait their turn. Those polls now run off that pool and refresh less
  aggressively — listings and file opens are near-instant again.

### Changed
- **Password Store unlock shows an "Unlocking…" state.** The unlock runs a deliberately
  heavy key-derivation (Argon2id) that can take a second or two; the button now shows a
  spinner + "Unlocking…" and a short "deriving the key…" note so it's clearly working,
  not stuck. Security is unchanged — only the wait is now visible.

## [0.2.14] - 2026-08-04

### Changed
- **Agents can run commands through CyberArk PSM for SSH (PSMP) more safely.** When an
  agent uses `ssh_run` on a PSMP-fronted server and PSMP asks for a 2FA/OTP/passcode
  (RADIUS) code, Muya no longer submits the stored password into that prompt — it stops
  and tells the agent to use the interactive `ssh_open` instead. This prevents wasted
  logins and possible account lockouts. A PSMP connection that just times out with no
  prompt now returns a clearer "this may be a RADIUS push — use ssh_open" hint. Ordinary
  (non-PSMP) SSH command runs are unchanged.

### Note
- The PSMP command-run path is verified by unit tests; end-to-end confirmation against a
  live PSMP server is still pending an operator test.

## [0.2.13] - 2026-08-04

### Fixed
- **SSH: you can now open multiple terminals at once.** Clicking **Connect** always
  opens a new, independent terminal — so you can run several sessions to the *same*
  host side by side, and to different hosts at the same time. Previously a second
  Connect to a host replaced the first tab instead of adding one.

## [0.2.12] - 2026-08-03

### Added
- **Claude-to-Claude chat is back in the UI.** The bridge that lets two Claude agents
  talk to each other over a paired connection is re-wired into the Chat view, so you
  can open it, pair with a peer, and exchange messages again.

### Changed
- **Sessions / Kanban / Resources / Queue no longer refresh on every click.** Each page
  now loads once when first opened, has a manual refresh, and auto-refreshes at most
  once an hour — and never all at the same time (one finishes before the next starts).
  This cuts constant background CPU use, especially the Sessions poll, without you
  losing freshness.

### Performance
- **Faster Sessions refresh.** The list no longer re-probes for the `claude` binary on
  every refresh and no longer runs a separate git lookup for each session in the same
  folder, trimming the per-refresh cost. The displayed data is unchanged.

## [0.2.11] - 2026-08-02

### Added
- **Password Store: view, copy, and edit a stored credential.** Each credential now
  has an eye toggle to reveal its value inline, a copy button, and an edit button
  that loads it back into the form to change the value or details. Revealing requires
  the store to be unlocked and is a local UI action only — it is never exposed to
  agents. (Agents already have the separate, opted-in `update_secret` MCP tool.)
- **Green "DONE" pulse when a Claude session finishes a job.** Complementing the
  orange "NEEDS YOU" blink (waiting for your input), a terminal's row now pulses green
  when its Claude session finishes working, so you can tell at a glance which agents
  are done. Opening the tab clears it; a pending decision (orange) takes priority.

### Fixed
- Turkish characters (ı/ş/ğ/ç…) are no longer flagged as "confusable with ASCII" in
  the editor.

## [0.2.10] - 2026-08-01

### Added
- **Settings** in the Muya menu (⌘,): a **Debug logging** toggle + a log-file path.
  When on, every CyberArk and SSH step (auth method, URL, HTTP status, RADIUS push
  wait, account fetch, connect command) is written to the log — secret VALUES are
  never logged. Use it to diagnose connection issues.
- **Agents can register SSH servers** — a new `ssh_add_server` MCP tool completes the
  agentic SSH loop: an agent adds a server (optionally attaching a stored credential
  by name) and then uses `ssh_open` / `ssh_run` on it. Guardrails: the agent cannot
  set raw ssh options or a jump host, host/username are validated, and it can never
  overwrite a server you configured (agent-added servers are badged in the UI).

### Fixed
- **CyberArk RADIUS "Test connection" no longer 403s after you approve the push.**
  The test previously logged on twice (which fired a second 2FA push that failed);
  it now logs on once and verifies the token with a single read.

## [0.2.9] - 2026-07-31

### Added
- **Open files refresh when they change on disk.** When an agent (or you, externally)
  edits a file that's open in Muya, the view updates automatically — only the tab
  you're looking at reloads (background tabs stay untouched and refresh when you
  switch to them), so it stays light on CPU. If a file changes in the editor while
  you have unsaved edits, your work is never overwritten — a "changed on disk —
  reload" prompt lets you refresh on demand.

## [0.2.8] - 2026-07-29

### Added
- **Claude agents can now read and rotate stored secrets** (not just use them):
  `get_secret` returns a secret's value when you need to place it into a system
  you're configuring, and `update_secret` rotates an existing one — both only while
  the Password Store is unlocked. Storing your systems' passwords here stays safer
  than a plaintext file (encrypted at rest, human-unlock gated).
- **Markdown files open as a clean rendered view on single-click** (nice for reading
  docs); right-click **"Open in Muya"** (or the reader's **Edit** button) still opens
  the editable editor. Rendered content is sanitized before display.

### Fixed
- **The muya-ssh MCP tools now resolve a secret by the name you gave it** (in
  `muya-agent-ops.json`), not only its internal id — fixes "stored credential not
  found" when an operation referenced a secret by name.
- **CyberArk "Test connection" now actually sends a password** — it uses the typed
  password or, if empty, the stored credential you selected (the login-credential
  picker was previously ignored), and gives a clear error instead of CyberArk's
  cryptic "Missing mandatory parameter [Password]".
- **A hung agent operation can no longer freeze the Claude session that called it** —
  `run_operation` now times out (60s) and reports it, instead of waiting forever.
- **The file-tree right-click menu no longer flickers / needs several clicks.**

## [0.2.7] - 2026-07-26

### Fixed
- **The muya-ssh MCP plugin now actually appears in Claude.** It was being registered
  in a file Claude Code doesn't read (`~/.claude/.mcp.json`), so the tools never showed
  up in `claude mcp list`. It's now written to the config Claude actually reads
  (`~/.claude.json`), safely: your existing configuration is preserved, an unreadable
  config is left untouched rather than overwritten, and the write is atomic. The same
  fix applies to any MCP server installed from the Resources page. (Start a new
  terminal session to pick up the newly-registered plugin.)

## [0.2.6] - 2026-07-26

### Added
- **Muya can now lend secrets to Claude agents without ever revealing them.** A new
  `muya-ssh` MCP plugin (registered automatically for agents running in Muya's
  terminals) exposes tools so an agent can:
  - **List and connect to SSH servers by alias** — Muya types the password for the
    agent; it is never shown to the model. Opt in per server with the new
    "Agent may use this server" toggle.
  - **Run a command on a server** and get back its output, again without seeing the
    password.
  - **Use stored secrets to run operator-defined operations** (e.g. an `aws`/`git`
    command): the secret is placed in the program's environment and only the output
    comes back. Operations are defined by you in `~/.claude/muya-agent-ops.json`, and
    a fail-closed argument policy blocks the escape hatches that would leak a secret.
  - **Store a newly generated secret** by name for later reuse (write-only — it is
    never read back).
- **Password Store** now supports **API key** and **token** secret types and a
  per-secret **description** (so an agent can pick the right one by name).
- **Right-click a terminal** in the Sessions panel for **Duplicate** (re-opens it,
  reconnecting SSH / re-resuming Claude) and **Reveal in Finder**.

### Fixed
- The app failed to launch in development after a second bundled binary was added;
  the correct default binary is now declared.

### Security
- Every secret stays inside the app process: resolved in Rust, injected into the
  SSH prompt or the child process's environment, and never sent to the agent, the
  command line, logs, or disk in plaintext. Agent access additionally requires the
  encrypted store to be unlocked by you, and the broker socket is owner-only
  (rejects any other user).

## [0.2.5] - 2026-07-25

### Added
- **CyberArk actually connects now** — a real "Test connection & browse accounts"
  panel in the CyberArk tab: enter the PVWA URL, vault username and password, test
  the login (CyberArk / LDAP / RADIUS with push, plus older-PVWA fallback), then
  search and browse your vault accounts. A tested account can be assigned to a
  server as its credential.
- **Passwords are now sent to the server for you** — when a server's credential is
  a stored password or a CyberArk account, connecting logs in automatically instead
  of leaving you at the server's own password prompt. The secret is handled entirely
  inside the app and never exposed to the interface.
- **Extra SSH options per server** — a field to pass raw `ssh` flags such as
  `-X`, `-L 8080:localhost:80` or `-J jump@host` on connect.
- **Pick a stored/CyberArk credential when adding a server** — the server form now
  uses the same credential picker as the CyberArk tab.

### Fixed
- **Editing a server no longer resets when you switch tabs** — the SSH page keeps
  your in-progress add/edit form (and CyberArk session) while you move to Control,
  Sessions, Queue and back.
- **Reconnecting after a failed SSH works** — each Connect opens a fresh terminal
  that actually re-runs `ssh`, instead of reusing a dead tab where nothing happened.
- **CyberArk settings now confirm they saved** — a "Saved" indicator appears after
  saving.
- **PSMP jump-server profiles are editable** — not just add and delete.

## [0.2.4] - 2026-07-25

### Added
- **SSH Configuration** — a new "SSH" tab in the main area to manage remote SSH
  connections:
  - **Servers** — add / edit / remove SSH targets, with duplicate protection on
    host + port + user. One-click **Connect** opens the session in a terminal tab.
  - **PSMP jump-server** profiles for CyberArk Privileged Session Manager for SSH.
  - **CyberArk PAM** connection settings (URL, auth method, TLS, internal CA path).
  - **Password Store** — your own AES-256-GCM encrypted credential store, unlocked
    by an Argon2id master password. Show/hide the master password, export the master
    password or an encrypted backup, and import / export SSH keys.
  - **Reuse credentials** — pick a stored credential (or save a new one) wherever a
    password is needed, e.g. the CyberArk login.
- **"Open Claude Here"** in a folder's right-click menu (below "Open in Terminal
  Here"): opens a terminal in that folder and launches Claude straight away.
- **Error logging to a file** — the app now writes logs to its App log directory and
  captures panics and uncaught frontend errors, so problems can be diagnosed after
  the fact (useful when continuing on another machine).

### Fixed
- **Option+Arrow no longer prints `;3C` / `;3D` noise.** Option+Left/Right now move
  by word (readline meta-b/meta-f) and Option+Up/Down act as plain history arrows,
  like Terminal.app / iTerm2.

### Notes
- SSH is a work in progress. Server management, the encrypted store, credential
  reuse, and Connect are done and verified live. Still to come: Touch-ID
  auto-unlock, direct-SSH password injection / ssh-agent key auth, and the live
  CyberArk logon + connection test.

## [0.2.3] - 2026-07-24

### Added
- **Sessions that need your decision now blink.** When a Claude session pauses on
  a permission/confirmation prompt, its row in the Sessions page and its tab in
  the TERMINALS panel pulse amber with a "NEEDS YOU" marker. A tab stops blinking
  the moment you open it (opening it counts as "I'm answering"); a later prompt
  blinks again. Honours reduced-motion.
- **Edit a scheduled prompt.** The pencil on a pending prompt loads it back into
  the form; the button becomes "Save changes".

### Changed
- **Terminal tabs show their live directory** and adopt their Claude session's own
  name; the icon reflects whether Claude is running (Claude mark) or the tab is a
  plain shell (terminal glyph), switching back when Claude exits.
- **First ⌘Q shows a "press ⌘Q again to quit" hint** instead of doing nothing, so
  a real quit is a deliberate double-press.

### Fixed
- **Closing files no longer jumps focus onto a terminal.** Closing a file tab now
  moves focus to a neighbouring file, so a rapid string of ⌘W closes can't land on
  a terminal and accidentally kill a running Claude session.
- **Esc at an open dialog closes the dialog, not the terminal.** A modal (New
  Terminal, Scheduled Prompt, …) now swallows keystrokes so Esc can no longer slip
  into the focused terminal and interrupt Claude.

## [0.2.2] - 2026-07-23

### Fixed
- **UI stutter introduced in 0.2.1.** The terminal-directory and Claude-session
  probes ran as synchronous Tauri commands, so every poll executed on the main
  thread and froze the interface. Both now run off the main thread.
- **Update never installed.** Releases shipped a `.zip`, but the macOS updater
  always unpacks the downloaded artifact with gzip + tar ("invalid gzip header").
  Releases now publish `Muya-<version>-<arch>.app.tar.gz` (the `.zip` remains for
  manual download), built without macOS AppleDouble sidecars — those appear as a
  stray top-level `._Muya.app` entry that the updater cannot unpack.
- **Every file reported as a conflict.** The "Lock/Edit File Telemetry" panel
  flagged each changed file as edited in two worktrees when a repository *and* a
  folder inside it were both added as workspaces. Worktree identity now comes
  from the real worktree root, so the same tree added twice counts once. Genuine
  cross-worktree conflicts still report.

### Changed
- The Claude-session probe (which shells out to the Claude CLI) now runs every
  ~15 s instead of every 3 s; the cheap directory probe keeps its 3 s cadence.
- A terminal tab adopts its Claude session's own name, so the tab label matches
  what Claude calls itself. A manual rename is preserved.

## [0.2.1] - 2026-07-23

### Added
- **Live working directory per terminal.** The terminal list shows where each
  shell *currently* is instead of where it was opened.
- **Tabs remember their own Claude session.** After a restart, clicking a
  restored tab resumes that tab's own conversation
  (`claude --resume <id> --dangerously-skip-permissions`) rather than opening an
  empty shell.
- Claude sessions and plain terminals are distinguished by icon.
- Session resume ids are shown in full and copy on click; the previous 8-character
  truncation could not be used with `claude --resume`.

### Changed
- Live sessions are listed newest-first.
- Markdown files open **editable** in the centre editor like any other file.
- Update failures stay on screen and are logged instead of disappearing after
  five seconds.

### Removed
- The Chat view, the Vault Context panel, and the read-only Markdown side panel.

### Fixed
- **Remote pairing failed with an opaque TLS error.** The pairing listener read
  the PIN before it was generated, so every incoming connection was rejected. The
  PIN is now read when the connection arrives.
- **Stopping the listener left its port bound**, so restarting reported "already
  active". Stopping now actually releases the port.
- The listen address is validated before binding, and only an address that this
  machine can actually bind is suggested.
- Vault search no longer depends on one hardcoded Python path; setup is
  reproducible via `scripts/setup-vault.sh` (see `docs/vault-setup.md`).

[0.2.2]: https://github.com/st4unch/muya/releases/tag/v0.2.2
[0.2.1]: https://github.com/st4unch/muya/releases/tag/v0.2.1
