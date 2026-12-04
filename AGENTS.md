# GenAImage Bridge

This repository is a small local HTTP/WebSocket bridge for ComfyUI and Ollama. ComfyUI owns generation and workflows; Ollama owns local language models. The bridge only forwards API traffic.

## Boundaries

- The only runtime package is `crates/genaimage-bridge`.
- Keep forwarding transparent: do not rewrite prompts, workflow JSON, model names, seeds, or settings.
- Do not add a GenAImage web UI, workflow/run state, model manager, assistant, or user-facing CLI.
- Keep the listener loopback-only by default. In Compose, bind inside the container but publish host ports on `127.0.0.1` only.
- Upstream URLs are loopback or the fixed Compose services `comfyui` and `ollama`. Do not follow redirects or allow public hosts.
- Never install or silently substitute ComfyUI models or custom nodes.
- Keep documentation and user-facing text in English (UK).

## Validation

- Run `cargo fmt --all -- --check`, `cargo test -p genaimage-bridge`, and `cargo clippy -p genaimage-bridge --all-targets -- -D warnings`.
- Validate the resolved Compose files with `docker compose -f compose.yaml config --format json | python3 scripts/check_compose_config.py`.
- The Compose CI also checks the CPU, NVIDIA and ROCm configurations.
- Keep the Docker build small and measure its image size in CI.

See [ADR 0001](docs/adr/0001-target-architecture.md) and [architecture](docs/architecture.md).
