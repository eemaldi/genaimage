Read the repository-root `AGENTS.md` and `docs/adr/0001-target-architecture.md`
before making changes.

This is a local ComfyUI ROCm environment, not an application. Keep ComfyUI as
the only runtime service. Do not add a bridge, Ollama, NVIDIA mode, workflow
management, an assistant or an application CLI.

Do not install Python, PyTorch or ROCm userspace packages on the Fedora host.
Pin the Ubuntu ROCm/PyTorch image by digest, ComfyUI by commit and Python
dependencies by exact versions in `requirements.lock`. Bind ComfyUI to `127.0.0.1:8188`, pass only the GPU
devices and group IDs needed, and keep user data in `data/`. Do not download
models or install custom nodes automatically. Account for SELinux on bind
mounts and use English (UK) in documentation.

Run the Compose configuration checks and focused Python tests in `AGENTS.md`.
