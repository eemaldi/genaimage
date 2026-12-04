# ComfyUI ROCm environment

A reproducible, local ComfyUI environment for AMD RDNA 4 GPUs, including the
Radeon RX 9070 XT (`gfx1201`). Docker provides the Ubuntu ROCm/PyTorch userspace;
the host supplies the AMDGPU kernel driver and device nodes. Do not install
Python, PyTorch or ROCm userspace packages on Fedora.

## Requirements

- Docker Engine with Docker Compose v2 or newer.
- A host AMDGPU driver that exposes `/dev/kfd` and `/dev/dri/renderD*`.
- An AMD GPU supported by the selected ROCm release.
- Host video/render group IDs and write access to this repository's `data/`
  directory.

The tested host here is Nobara Linux 44 (Fedora-derived), with SELinux
disabled. AMD currently documents Ubuntu and selected enterprise Linux
distributions for ROCm Radeon support; other Fedora-derived hosts are outside
that official host OS matrix even when device passthrough works.

## Pinned runtime

| Component | Version |
| --- | --- |
| ROCm userspace | 7.2.1 |
| PyTorch | 2.9.1+rocm7.2.1.gitff65f5bc |
| HIP runtime | 7.2.53211-e1a6bc5663 |
| Python | 3.12.3 |
| Dependency installer | uv 0.13.13, pinned by digest and mounted only during build |
| ComfyUI | v0.46.0, commit `a277b5bf213e8a44fa34817b7770b54f86ef4cea` |
| Base image | `rocm/pytorch:rocm7.2.1_ubuntu24.04_py3.12_pytorch_release_2.9.1`, pinned by digest in `Dockerfile` |
| Python dependencies | Exact versions in `requirements.lock`, installed without dependency resolution |

The build uses the pinned `uv` binary only to install the existing
requirements-style lock with `--no-deps`. This deliberately avoids resolving
over AMD's ROCm-specific PyTorch packages. `uv` is mounted temporarily during
the image build; it is not part of the runtime image and is not installed on
the Fedora host.

No models or custom nodes are bundled or downloaded.

## Configure and start

```sh
cp .env.example .env
```

Set `COMFYUI_UID` and `COMFYUI_GID` to the values from `id -u` and `id -g`.
Set `VIDEO_GID` and `RENDER_GID` to the numeric group IDs from
`getent group video render` (this host uses 39 and 105).

Start and stop the environment:

```sh
docker compose up -d
docker compose down
```

Open [http://localhost:8188](http://localhost:8188). The published port binds
to `127.0.0.1` only. Compose passes `/dev/kfd` and `/dev/dri` to the container
and adds only the video/render groups; it does not use `--privileged`.

## Useful commands

```sh
docker compose ps
docker compose logs --tail=100 -f comfyui
docker compose restart comfyui
docker compose up -d --force-recreate comfyui
docker compose up -d --build --force-recreate comfyui
curl --fail http://127.0.0.1:8188/system_stats
```

`restart` restarts the running service without rebuilding it. Use
`--force-recreate` to replace its container, and add `--build` when the image
needs rebuilding.

To remove and start the container again:

```sh
docker compose down
docker compose up -d
```

This removes the container and Compose network but keeps host data in `data/`.
Do not add `--volumes` or delete `data/` unless you intend to remove persistent
models, workflows, settings, inputs and outputs. A workflow restored by the
browser is separate from the container; restarting Compose will not clear it.
Close or discard that workflow in ComfyUI, or clear the browser's site data for
`http://127.0.0.1:8188`.

If ComfyUI reports permission errors writing input, output, settings or
workflows, and `.env` uses your current host IDs, restore ownership with:

```sh
sudo chown -R "$(id -u):$(id -g)" data/input data/output data/user data/workflows
```

The bind mounts use the private SELinux `:Z` label. If SELinux is enforcing,
Docker labels the project data for this container; do not share these private
directories with other containers without changing to an appropriate shared
label.

## Persistent data

All ComfyUI state is under the git-ignored `data/` directory:

| Host path | Container path | Contents |
| --- | --- | --- |
| `data/models/` | `/opt/comfyui/models/` | Checkpoints, LoRAs, ControlNet, VAE, CLIP and upscalers |
| `data/custom_nodes/` | `/opt/comfyui/custom_nodes/` | Manually installed custom nodes |
| `data/input/` | `/opt/comfyui/input/` | Input images |
| `data/output/` | `/opt/comfyui/output/` | Generated images |
| `data/user/` | `/opt/comfyui/user/` | ComfyUI user settings |
| `data/workflows/` | `/opt/comfyui/user/default/workflows/` | User workflows |

Compose creates missing host directories. `docker compose down` does not delete
them. Do not use `docker compose down --volumes` as a cleanup shortcut.

To add a checkpoint, place a legally obtained model file under
`data/models/checkpoints/`, then refresh ComfyUI. No model download is performed
by this project.

### Custom nodes

No custom nodes are installed by default. For each node you choose to add,
review its source and dependencies, clone it into `data/custom_nodes/`, and
check out a full commit SHA rather than a moving branch or tag. Record its
repository URL, commit and any pinned dependencies in your own change log.
Restart ComfyUI after installation. Avoid running unreviewed install scripts.

## Verify GPU access

```sh
docker compose exec comfyui python3 -c \
  'import torch; print(torch.__version__); print(torch.version.hip); print(torch.cuda.is_available()); print(torch.cuda.get_device_name(0)); print(torch.cuda.get_device_properties(0).gcnArchName); x=torch.ones(2, device="cuda"); print((x * x).tolist())'
curl --fail http://127.0.0.1:8188/system_stats
```

On the tested image, PyTorch reports `AMD Radeon RX 9070 XT` and architecture
`gfx1201`. Device display names can vary with the installed driver and ROCm
stack, so check both values on other hosts.

See [Compose operations](docs/compose.md), [architecture](docs/architecture.md)
and [ADR 0001](docs/adr/0001-target-architecture.md) for details.
