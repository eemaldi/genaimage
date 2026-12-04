# ADR 0001: Local ComfyUI ROCm environment

- **Status:** Accepted
- **Scope:** Repository product direction

## Context

This repository is a local ComfyUI environment for an AMD Radeon RX 9070 XT.
The host provides the AMDGPU kernel driver and device nodes; the container
provides an isolated Ubuntu ROCm/PyTorch userspace and ComfyUI.

Maintaining a separate bridge, Ollama service, accelerator matrix or
application interface adds components that are not needed for this machine's
image-generation environment.

## Decision

- Run ComfyUI as the only service in Docker Compose.
- Use an AMD ROCm/PyTorch image based on Ubuntu, pinned by an immutable digest.
- Pin the ComfyUI source to a full commit and additional Python dependencies
  by exact version.
- Pass `/dev/kfd` and `/dev/dri` to the container, plus the host video/render
  group IDs. Do not use `--privileged`.
- Publish ComfyUI on `127.0.0.1:8188` only.
- Keep models, custom nodes, workflows, input, output and user settings in
  host-side bind mounts. Do not download models or install custom nodes
  automatically.
- Do not install Python, PyTorch or ROCm userspace packages on Fedora.

## Consequences

- ComfyUI owns its workflows, queue, user interface and generated images.
- A new setup contains no model weights; generation requires a user-provided
  model file.
- GPU operation depends on host driver/device access and matching numeric
  render/video group IDs.
- SELinux-enabled hosts need private bind-mount labels. This project uses
  `:Z` for its single-container data mounts.
- The project deliberately does not support CPU, NVIDIA, Ollama or bridge
  deployment modes.
