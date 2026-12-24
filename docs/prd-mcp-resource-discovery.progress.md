---
status: complete
prd: docs/prd-mcp-resource-discovery.md
started: 2026-12-18
---

## Decisions

- Two tools cover all four resource types. Search and detail have different response sizes and permission implications.
- Match inventory metadata locally so discovery stays fast and resource details stay out of model reranking requests.
- Build on Muya 5.0.24 (30d7836b) in an isolated worktree.

## Verification

- `verify-mcp-resources.py` exercised the real broker and MCP sidecar under a private home. 19 passed, including all four kinds, skill and agent instructions, plugin components, hook metadata, compact routing and Inventory disabled.
- MCP and catalog suites passed 58 tests. Three classic-oracle checks and the release-mode benchmark kept their existing ignore settings.
- Stable copy suite passed 2 tests, including the final tool schema fingerprint `72ef4a4d`.
- The full tool list contains 56 tools, with the 45 classic definitions byte-for-byte identical. The compact list has 9 entries.
