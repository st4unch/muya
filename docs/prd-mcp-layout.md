# MCP page redesign · design proposal

Goal — find a server, identify its owner and take a permitted action without scrolling past settings. Keep the existing Muya window, rail, title bar, Close action and keyboard behavior. The HTML study shows the page content only. Example records are synthetic.

## Information architecture

- **Servers** opens first. Search name, owner or scope locally. Count visible / total server rows, including the built-in entry. Keep a stable order and selection across reloads. Show owner, connection, reported status and available switch in a single line. Select a row to inspect it. No selection initially in production. The study opens on an imported server to illustrate the actions.
- **Inventory** owns the scanned count (37 in the reference), scan age, warnings, workspace filter, source details and List / Compare. Compare spans all roots even if List has a workspace selected. Hide that filter in Compare and restore it on return. Keep the last snapshot while refreshing and distinguish incomplete scans from empty results.
- **Activity** shows recent gateway calls by time, session, result and tool. Filter failures locally. Keep gateway and client audits separate. A call failure does not establish server health.
- **Gateway** groups mode, reply format and model-assisted search in native settings rows. Keep the compact mode permission warning visible before selection, explain when changes apply, retain quota text, provider-specific controls, Test, Save, Refresh and errors. Show current mode in the tab.
- Pending requests remain visible across tabs and filters. Review the exact request before approving. Never hide a sandbox warning in an overflow menu.

## Acceptance

At 1440 × 900 show at least ten server rows in the content area. At narrow widths move detail into a sheet and secondary fields into detail. Support keyboard row navigation, Return, Escape, accessible status text, both themes and long project names. Preserve existing confirmations. No new polling, network calls, stored preferences or server schema.

## Approved extension · per-server tools

This extension supersedes the layout-only constraints on storage, width and service calls for tool management. The HTML study predates this extension. Preserve existing behavior until the operator saves a change.

Select a server to open **Overview / Tools / Activity / Settings**. Expand the inspector for Tools or use a full-width detail view with Back on narrow screens. Preserve the list query, selection and scroll. Overview shows source, status, connection and discovered count. Settings contains existing server controls. Activity filters existing redacted history to this server and optionally a tool.

1. **Tools** lists original names, aliases, descriptions, enabled state, approval requirement and Edit. Search both names. Distinguish undiscovered, loading, empty, stale and error. Use cached metadata first. Refresh explicitly, respecting disabled and pending states. Show only available metadata for built-ins and direct clients. Explain that Muya controls apply only to calls routed through it. Never silently migrate a client.
2. **Edit** shows original and effective values side by side. Allow a unique alias, model-facing description, enable switch, Ask every time and optional non-sensitive parameter defaults. Display the original input schema read-only. Validate aliases against all exposed names and validate defaults against the schema. Explicit arguments win, including false and zero. No stored credentials. Reset to Original removes only this tool’s overrides after showing the changes. Never modify the server implementation.
3. **Enforcement** stores local overrides by stable server identity and original tool ID. Revalidate after discovery changes and prevent stale policies from transferring to a replacement server. Apply consistently to Full and Compact listing, search, describe and dispatch. Resolve aliases to the canonical identity before checks. Block disabled tools even by original ID or stale session. Require fresh approval for each effective invocation when configured. Bind consent to the exact request, expire on change or timeout and deny on rejection. Preserve all existing restrictions, hooks and audit attribution. Explain when a new session is needed for discovery.
4. **Test Tool** opens an input form, previews effective arguments with sensitive values masked and requires explicit Run with a side-effect warning. Use the same enforcement path. Show result or actionable error, duration and redacted history. Do not persist raw payloads or secrets. Never execute on selection or save.
