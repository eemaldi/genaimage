# Compose operations

The project runs one service: ComfyUI with the AMD ROCm/PyTorch userspace in an
Ubuntu 24.04 container. The host supplies the kernel driver and GPU devices.
No bridge, Ollama or NVIDIA service is included.

## Start and stop

```sh
cp .env.example .env
docker compose up -d
docker compose ps
docker compose logs -f comfyui
docker compose down
```

Compose builds the image when it is missing. The first build downloads the
10-GB-class ROCm/PyTorch base image and pinned Python dependencies. The web
interface is published only on `127.0.0.1:8188`.
The build mounts a digest-pinned `uv` binary temporarily to install the exact
requirements lock; `uv` is not included in the running image.

The tested local image occupies 44,179,616,209 bytes (about 41.1 GiB
uncompressed). Allow enough host disk space for the image and Docker build
cache.

## GPU access and permissions

The service receives only `/dev/kfd` and `/dev/dri`; it does not use
`privileged`, host networking, extra Linux capabilities or relaxed seccomp.
`group_add` passes the numeric `video` and `render` group IDs. Read the local
IDs with:

```sh
getent group video render
id -u
id -g
```

Set `COMFYUI_UID`, `COMFYUI_GID`, `VIDEO_GID` and `RENDER_GID` in `.env`. The
container process runs with the selected host UID/GID so it can write to the
bind-mounted directories.

Confirm that the host provides the devices before starting:

```sh
ls -l /dev/kfd /dev/dri/renderD*
```

The Compose mounts use `:Z` to assign private SELinux labels on SELinux-enabled
hosts. Keep the data private to this service. On systems with SELinux disabled,
Docker ignores the relabel request. If your Docker Engine does not support
SELinux bind relabelling, update the mount suffixes for your host before
starting.

## Persistent data layout

ComfyUI data stays outside the container in the git-ignored `data/` directory:

| Host path | Container path |
| --- | --- |
| `data/models/` | `/opt/comfyui/models/` |
| `data/custom_nodes/` | `/opt/comfyui/custom_nodes/` |
| `data/input/` | `/opt/comfyui/input/` |
| `data/output/` | `/opt/comfyui/output/` |
| `data/user/` | `/opt/comfyui/user/` |
| `data/workflows/` | `/opt/comfyui/user/default/workflows/` |

ComfyUI creates model subdirectories such as `checkpoints`, `loras`,
`controlnet`, `vae`, `upscale_models` and `clip` under `data/models/`.
`docker compose down` removes the container but keeps all host files. Do not
delete `data/` to reset the container.

## Runtime verification

```sh
docker compose exec comfyui python3 -c \
  'import torch; print("torch", torch.__version__); print("HIP", torch.version.hip); print("available", torch.cuda.is_available()); p=torch.cuda.get_device_properties(0); print("device", p.name, p.gcnArchName); x=torch.ones(2, device="cuda"); print((x * x).tolist())'
curl --fail http://127.0.0.1:8188/system_stats
```

For the RX 9070 XT, the tested image reports `AMD Radeon RX 9070 XT` and
architecture `gfx1201`. Image generation additionally requires a model file
under `data/models/`; the project does not download one.
