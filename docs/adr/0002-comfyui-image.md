# ADR 0002: Pinned AMD ROCm/PyTorch image

- **Status:** Accepted

## Context

ComfyUI needs a compatible ROCm userspace and PyTorch build for the RX 9070 XT
(`gfx1201`). A generic Python image plus a guessed PyTorch wheel is not enough
to establish support. AMD publishes a tested PyTorch container image for
Ubuntu 24.04 and ROCm 7.2.1.

## Decision

- Use `rocm/pytorch:rocm7.2.1_ubuntu24.04_py3.12_pytorch_release_2.9.1`,
  pinned by its verified Docker Hub digest.
- Pin ComfyUI v0.46.0 to commit
  `a277b5bf213e8a44fa34817b7770b54f86ef4cea`.
- Resolve ComfyUI's additional Python requirements into an exact-version lock;
  install from that lock with version- and digest-pinned `uv`, without allowing
  dependency resolution to replace the ROCm PyTorch packages in the base image.
- Mount the pinned `uv` binary only during the Docker build. Do not include it
  in the runtime image or install Python tooling on the host.
- Keep the pip-compatible `requirements.lock` and install it with `--no-deps`;
  a normal dependency sync could alter or remove ROCm-specific packages supplied
  by AMD's base image.
- Pass only required GPU devices and render/video groups. Do not request
  `--privileged`, host networking or relaxed seccomp.
- Run the container process as the configured host UID/GID for bind-mount
  writes.

## Consequences

- The pinned base image is approximately 10.7 GB before ComfyUI dependencies.
- The first start requires a network connection to retrieve the base image and
  source/dependency artefacts.
- The host kernel driver and device nodes remain prerequisites; the container
  does not install Fedora host drivers.
- The exact PyTorch device display name is runtime-dependent. Validate the
  device architecture as `gfx1201` and run a GPU tensor operation.
- Updates to ROCm, PyTorch, ComfyUI or Python dependencies are explicit
  reviewed pin changes.
