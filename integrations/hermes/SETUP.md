# Computer Use × Hermes

Replace `/ABS/PATH/TO/computer-use` below with this repository's absolute path.

## 1. MCP server

```bash
hermes mcp add computer-use -- node /ABS/PATH/TO/computer-use/src/mcp/main.js
```

(or add to the Hermes config under `mcp_servers` — the server speaks plain MCP
over stdio: `node /ABS/PATH/TO/computer-use/src/mcp/main.js`.)

Verify the `computer_*` tools appear in your Hermes tool list.

## 2. Skill

Copy `skill/computer-use` into your Hermes skills directory (e.g.
`~/.hermes/skills/computer-use/SKILL.md`), or load it from this
directory. It tells the model how to drive the tools (observe → act → verify).
Computer Use is no-overlay: nothing is drawn on your screen.

## 3. CLI fallback

The same operations are available without MCP:

```bash
computer-use windows
computer-use state 1001 --query Search
computer-use act '[{"type":"click","element_id":"ax:12","window_id":1001}]'
computer-use observe --fps 2 --seconds 5
```

## 4. No overlay

Computer Use draws nothing on the screen — there is no Electron overlay and the
bundled Linux helper is started with `CUS_LINUX_WINDOW_CURSOR=disabled` so it
never maps a fake-cursor window.

## 5. Use this project as Hermes' `computer_use` backend (provider plugin)

Hermes' built-in `computer_use` tool normally drives cua-driver. To make this
project's no-overlay daemon the default driver instead, install the provider
plugin shipped in `computer-use-provider/` and select it:

```bash
cp -r computer-use-provider ~/.hermes/plugins/computer-use
hermes config set computer_use.backend computer-use
hermes computer-use status     # -> Computer Use backend: computer-use ... available
hermes computer-use doctor     # project / node / helper / daemon / no-overlay checks
```

The plugin (`~/.hermes/plugins/computer-use/`) maps Hermes' `computer_use`
actions onto this daemon's unix-socket RPC (`windows.list`, `window.state`,
`act`, `screenshot`): capture with the AT-SPI tree (elements clickable by index
through `element_id`), window-targeted background input by default,
`delivery_mode="foreground"` for desktop-wide input. The daemon is started on
demand and shared with the MCP server above. See
`computer-use-provider/README.md` for details and limitations (element bounds
are unknown, so pixel actions use `coordinate=`).
