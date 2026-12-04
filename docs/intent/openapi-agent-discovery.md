# Intent: OpenAPI agent discovery

Status: **parked** (2026-12-04). Not specced yet; start with the interview, then spec + plan.

## Idea

Make the generated OpenAPI document explicitly point clients to the agent-specific
instructions in `/llms.txt`.

## Already agreed

- Keep the detailed agent workflow rules in `/llms.txt`, rather than duplicating them in
  the OpenAPI document.
- Add an OpenAPI `externalDocs` link to the daemon's `/llms.txt` endpoint.
- Preserve the existing generated OpenAPI and Markdown documentation flow.

## Still open

- Whether the OpenAPI `info.description` should also be expanded beyond its current
  `/llms.txt` reference.
- Whether tests should assert the `externalDocs` URL and its relation to the configured
  server base URL.
- Whether the WebSocket-only methods and events need additional OpenAPI extensions.
