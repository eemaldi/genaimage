# Architecture decision records

ADRs record significant decisions, their context and consequences. Add a new
numbered record rather than rewriting the history of an accepted decision; link
superseding decisions where appropriate.

## Index

| ADR | Status | Decision |
| --- | --- | --- |
| [0001](0001-target-architecture.md) | Accepted | Target architecture |
| [0002](0002-comfyui-image.md) | Accepted | ComfyUI container image for Docker Compose |
| [0002](0002-guided-assistant-pipeline.md) | Accepted | Guided assistant pipeline for small local models (the tracker's "ADR 0002"; shares its number with the ComfyUI image record) |
| [0003](0003-runtime-plugin-model.md) | Proposed | Runtime plugin model: defer; external processes over JSON-RPC preferred over WASM |

## Template

Copy this structure into a new numbered ADR:

```markdown
# ADR NNNN: Title

- **Status:** Proposed | Accepted | Superseded

## Context

What problem and constraints motivate the decision?

## Decision

What is being decided, and what is explicitly out of scope?

## Consequences

What benefits, trade-offs and follow-up work result?
```
