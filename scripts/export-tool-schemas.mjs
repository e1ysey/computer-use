#!/usr/bin/env node
/**
 * Export the MCP tool definitions into a generic function-calling schema file
 * (integrations/generic/tool-schemas.json), the Claude Code / Codex / Hermes
 * skills already embed the same rules in prose.
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { toolSchemasForHarnesses } from "../src/mcp/tools.js";
import { VERSION } from "../src/shared/version.js";

const root = fileURLToPath(new URL("..", import.meta.url));
const out = path.join(root, "integrations", "generic", "tool-schemas.json");
fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(
  out,
  JSON.stringify(
    {
      $comment: `Computer Use v${VERSION} tool schemas — usable with standard function-calling APIs. Same tools as the MCP server (computer-use-mcp).`,
      tools: toolSchemasForHarnesses(),
    },
    null,
    2
  ) + "\n"
);
console.log(`wrote ${out} (${toolSchemasForHarnesses().length} tools)`);
