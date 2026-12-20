# Computer Use × Codex

The plugin directory `computer-use/` uses the same layout as the Codex plugin
marketplace (`.codex-plugin/plugin.json` + `.mcp.json` + `skills/`).

Replace `/ABS/PATH/TO/computer-use` in `.mcp.json` with this repository's absolute path.

## Use

1. Edit `computer-use/.mcp.json` and replace `/ABS/PATH/TO/computer-use` with this repo's
   absolute path.
2. Point Codex at the plugin directory (or copy `computer-use/` into your local
   marketplace `plugins/` folder and reference it from `marketplace.json`).
3. The MCP server registers the seven `computer_*` tools; the
   `computer-use` skill teaches the observe → act → verify loop.

## CLI fallback (no MCP)

```bash
computer-use windows
computer-use state 1001 --query Search
computer-use act '[{"type":"click","element_id":"ax:12","window_id":1001}]'
```
