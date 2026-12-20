# Generic integration

For any agent framework that is not MCP-native:

- `tool-schemas.json` — the seven `computer_*` tools with JSON Schema
  parameters (generated from the MCP server: `npm run export:schemas`).
  Use directly as standard function/tool definitions.
- `mcp-config.json` — a Claude-Desktop-style `mcpServers` block for MCP hosts
  that take a JSON config file.
- `../../sdks/python/computer_use_client.py` — stdlib Python client + mini CLI.
- `../../src/sdk/client.mjs` — zero-dependency Node client.

Any language can also speak the daemon's JSON-RPC over the unix socket
(`../../docs/PROTOCOL.md`) or call the `computer-use` CLI.
