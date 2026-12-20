# Computer Use × Claude Code

Two ways to give Claude Code Computer Use's desktop tools.

Replace `/ABS/PATH/TO/computer-use` below (and in the plugin `.mcp.json`) with this
repository's absolute path.

## 1. MCP server (recommended)

```bash
claude mcp add computer-use -- node /ABS/PATH/TO/computer-use/src/mcp/main.js
# user scope:
claude mcp add --scope user computer-use -- node /ABS/PATH/TO/computer-use/src/mcp/main.js
```

Check: `claude mcp list` should show `computer-use` as connected. The seven
`computer_*` tools appear as `mcp__computer-use__computer_windows` etc.

The MCP server starts the Computer Use daemon lazily on the first tool call.

## 2. Skill (optional, tells Claude how to use the tools)

Copy the skill into your skills directory:

```bash
mkdir -p ~/.claude/skills/computer-use
cp skill/computer-use/SKILL.md ~/.claude/skills/computer-use/SKILL.md
```

## 3. Plugin bundle (skill + MCP in one directory)

```bash
claude --plugin-dir /ABS/PATH/TO/computer-use/integrations/claude-code-plugin
```

The plugin directory contains `.claude-plugin/plugin.json`, `.mcp.json` (with an
absolute path placeholder to edit) and `skills/computer-use/SKILL.md`.

## Backend

On Linux X11 with the bundled vendor helper, nothing else is needed. Otherwise:

```bash
export COMPUTER_USE_BACKEND=mock            # try it with the virtual desktop
export COMPUTER_USE_BACKEND=helper COMPUTER_USE_HELPER_CMD="..."   # macOS / Windows helper
```
