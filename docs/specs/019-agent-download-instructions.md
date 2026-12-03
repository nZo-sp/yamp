---
status: done
---
# Spec 019: Agent download instructions

## Goals

Make the generated Markdown agent index unambiguously describe how agents should
organize downloaded music and maintain at least one hour of listening for a
requested category.

## Decisions

- The instructions belong in the Markdown agent index returned by `/` and
  `/llms.txt`; OpenAPI remains a machine-readable description of operations.
- Agents must represent `year`, `genre`, `language`, `vibe`, and the requested
  category as library tags. The recommended namespaced forms are
  `year:<value>`, `genre:<value>`, `language:<ISO-639-code>`,
  `vibe:<value>`, and `category:<value>`.
- Before downloading, agents query all matching songs and sum their
  `duration_ms`. Missing durations do not contribute to the total. If the
  total is below 3,600,000 ms, the agent searches and downloads enough songs
  for the requested category to reach at least one hour.
- Every downloaded song receives all applicable tags through
  `library.add_tag` after `download_finished` identifies its library id.

## Out of scope

- Automatic daemon-side downloading or tag inference.
- Changes to the OpenAPI schema or download job protocol.
