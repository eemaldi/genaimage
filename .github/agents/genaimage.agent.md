---
name: ComfyUI ROCm Environment
description: Maintain the local, pinned ComfyUI environment for AMD ROCm.
---

# ComfyUI ROCm Environment

Read `AGENTS.md` and ADR 0001. Keep this repository a single-service local
ComfyUI deployment for AMD ROCm.

Use the pinned Ubuntu/PyTorch image and ComfyUI revision. Keep service traffic
bound to loopback, pass only `/dev/kfd` and `/dev/dri` plus video/render group
IDs, and persist user data under `data/`. Do not add bridge/Ollama/NVIDIA
services, download models or install custom nodes automatically. Follow
`docs/compose.md` for storage and SELinux handling.
