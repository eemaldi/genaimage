---
name: GenAImage Bridge
description: Maintain the headless local ComfyUI and Ollama API bridge.
---

# GenAImage Bridge

Read `AGENTS.md` and ADR 0001. Keep this repository a transparent local bridge:
ComfyUI owns workflows and generation, and Ollama owns local language models.

Do not add a GenAImage web UI, workflow or run state, prompt rewriting, model
selection, assistant or application CLI. Forward API traffic without changing
request values. Preserve the loopback-only boundary and never log forwarded
request contents. See `docs/architecture.md` for routes.
