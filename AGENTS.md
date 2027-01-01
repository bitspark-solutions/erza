# Erza agent instructions

Also read and follow `agent.md` in this repository for project, build,
convention, worklog, and plan instructions.

## Memory and code graph MCP (mem0 + graphify)

Before every response:

- Query `mem0` (`mem0_search_memory`, project `erza`) for relevant
  memories, decisions, guidelines, preferences, and facts.
- Query `graphify` (`graphify_query`, `graphify_node`, `graphify_stats`,
  etc., `project_path: "/app/workspaces/erza"`) for relevant codebase
  structure, symbols, and relationships.
- Use the results as context. Skip when nothing is relevant.

After every response / completed work:

- Save durable new decisions, facts, guidelines, preferences, or
  findings to `mem0` (`mem0_add_memory`, project `erza`).
- If code changed, refresh the graph with `graphify_build`
  (`path: "/app/workspaces/erza"`).
- Only store genuinely useful information; never store secrets.
