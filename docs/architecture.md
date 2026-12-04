# Runtime architecture

The repository builds one local ComfyUI service. ComfyUI owns its API, user
interface, workflows, queue and generated images. The project does not add a
proxy, workflow manager, application API, model catalogue or assistant.

## Container

The runtime is based on AMD's versioned Ubuntu 24.04 ROCm/PyTorch image. Docker
contains Python, PyTorch/HIP, ROCm userspace and ComfyUI; none of those
userspace packages are installed on the host. The base image is pinned by
digest, ComfyUI is checked out at a full Git commit, and additional Python
packages are pinned by exact versions.

The container gets `/dev/kfd` and `/dev/dri` and the host video/render group
IDs. It runs as a non-root UID/GID matching the owner of the host data
directories. The host-published port is loopback-only (`127.0.0.1:8188`).

## Persistent data

Model files, custom nodes, user workflows, inputs, outputs and ComfyUI user
settings are bind-mounted from `data/`. Recreating or removing the container
does not delete these files. Model and custom-node installation is manual;
ComfyUI remains the source of truth for workflows and generation.

## Hardware expectations

The RX 9070 XT is RDNA 4, target `gfx1201`. The pinned image was verified to
report `AMD Radeon RX 9070 XT`; also verify the target using
`torch.cuda.get_device_properties(0).gcnArchName` and perform a small tensor
operation on `cuda`.
