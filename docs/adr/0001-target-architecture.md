# ADR 0001: Headless ComfyUI and Ollama bridge

- **Status:** Accepted
- **Scope:** Repository product direction

## Context

The previous GenAImage application accumulated workflow management, run state, an assistant, a server API and an embedded portal. These features duplicate responsibilities that belong to ComfyUI and add an operator application the project no longer intends to maintain.

Users need an easy, local connection to ComfyUI and Ollama without another generation interface or a second workflow system.

## Decision

- Retire the GenAImage portal, workflow/run orchestration, persistence, assistant and application CLI.
- Keep a small, headless bridge that forwards ComfyUI HTTP and WebSocket APIs and Ollama HTTP APIs.
- Do not rewrite request data. Callers provide ComfyUI API-format JSON and Ollama requests themselves.
- Keep Docker Compose as the simple local deployment for the bridge, ComfyUI and Ollama.
- Keep host-published services loopback-only. Permit only loopback upstreams or the fixed ComfyUI/Ollama Compose service names. Do not follow upstream redirects.
- Do not bundle, choose, download or replace models, workflows or custom nodes.

## Consequences

- ComfyUI is the only generation interface and owns its workflows, queue, outputs and settings.
- Ollama is the only local LLM runtime and owns its model catalogue and API.
- The bridge has no user or run database, configuration wizard, model roles, assistant, workflow manifests or generated web assets.
- Clients can use one bridge origin with `/comfyui` and `/ollama` prefixes, or use the services' native loopback origins directly.
- The existing application is retired rather than kept as a supported compatibility mode.
