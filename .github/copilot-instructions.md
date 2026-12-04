# Instructions for GitHub Copilot

Read the repository-root [AGENTS.md](../AGENTS.md) and
[ADR 0001](../docs/adr/0001-target-architecture.md) before making changes.

GenAImage Bridge is a headless forwarding layer between ComfyUI and Ollama.
Keep the bridge transparent: do not add workflows, run tracking, prompt
rewriting, model selection, an assistant, a web UI or an application CLI.
ComfyUI and Ollama remain the source of truth for their APIs and data.

Bind to loopback by default. In Compose, publish ports on `127.0.0.1` only.
Upstreams are loopback or the fixed Compose service hosts `comfyui` and
`ollama`; redirects are disabled and public targets are not allowed. Do not
log request bodies, prompts, model names, query strings or authorization
headers.

Run `cargo fmt --all -- --check`, `cargo test -p genaimage-bridge` and
`cargo clippy -p genaimage-bridge --all-targets -- -D warnings`. Validate
Compose with
`docker compose -f compose.yaml config --format json | python3 scripts/check_compose_config.py`.
