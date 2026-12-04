@AGENTS.md

Read [ADR 0001](docs/adr/0001-target-architecture.md) before architectural
changes. This repository is only a headless ComfyUI/Ollama API bridge; do not
restore the retired GenAImage web app, CLI, workflow management, run tracking
or assistant. Keep service traffic local, use loopback host bindings and never
rewrite or log forwarded request contents.
