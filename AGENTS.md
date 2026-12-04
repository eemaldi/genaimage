# ComfyUI ROCm environment

This repository builds one local ComfyUI service for AMD ROCm. ComfyUI owns
workflows, generation and user state; the project only provides a pinned
container environment.

## Boundaries

- The only runtime is ComfyUI in `compose.yaml`.
- Do not add a bridge, Ollama, NVIDIA support, application UI/CLI, workflow
  manager or assistant.
- Do not install Python, PyTorch or ROCm userspace packages on Fedora.
- Pin the Ubuntu ROCm/PyTorch base by digest, ComfyUI by full Git commit, and
  additional Python dependencies by exact versions in `requirements.lock`.
- Publish ComfyUI on `127.0.0.1:8188` only. Pass `/dev/kfd` and `/dev/dri` with
  the host render/video groups; do not use `--privileged`.
- Keep models, custom nodes, workflows, input, output and user settings in
  host-side `data/` bind mounts. Never download or substitute models or
  automatically install custom nodes.
- Keep user-facing text and documentation in English (UK).

## Validation

- `docker compose config --quiet`
- `docker compose -f compose.yaml config --format json | python3 scripts/check_compose_config.py`
- `python3 -m unittest discover -s scripts/tests -p 'test_*.py'`
- `docker compose build`
- With a running GPU container, verify PyTorch HIP, `torch.cuda.is_available()`,
  the `gfx1201` architecture and a small CUDA-device tensor operation.
- Check the ComfyUI endpoint with `curl --fail http://127.0.0.1:8188/system_stats`.

Read [ADR 0001](docs/adr/0001-target-architecture.md) before architectural
changes. See [Compose operations](docs/compose.md).
