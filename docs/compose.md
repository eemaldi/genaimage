# Docker Compose

`compose.yaml` runs the headless bridge, ComfyUI and Ollama on a private Compose network. Published ports are bound to `127.0.0.1`; there is no GenAImage web application or generated-run database.

## Start

```sh
cp .env.example .env
docker compose up -d --build
```

The default ComfyUI image runs on CPU. The first build downloads ComfyUI and the selected PyTorch wheels and can take several minutes. No models are bundled or pulled automatically.

The bridge is available at `http://127.0.0.1:8190`; ComfyUI's own interface is at `http://127.0.0.1:8188`. Ollama's native API is at `http://127.0.0.1:11434`.

## Accelerators

| Name | Command | ComfyUI torch index |
| --- | --- | --- |
| CPU (default) | `docker compose up -d` | `cpu` |
| NVIDIA | `docker compose -f compose.yaml -f compose.nvidia.yaml up -d` | `cu130` |
| AMD ROCm | `docker compose -f compose.yaml -f compose.rocm.yaml up -d` | `rocm7.2` |

To avoid repeating `-f`, set `COMPOSE_FILE=compose.yaml:compose.nvidia.yaml` or `compose.yaml:compose.rocm.yaml` in `.env`.

GPU variants do not fall back to CPU. NVIDIA requires the NVIDIA Container Toolkit and a driver supporting CUDA 13. AMD requires a supported ROCm 7.2 card; set `VIDEO_GID` and `RENDER_GID` in `.env` if the host group IDs differ from the defaults. The Ollama ROCm image and ComfyUI image receive the selected GPU devices.

## Models and persistent data

Pull a model into Ollama's persistent volume:

```sh
docker compose exec ollama ollama pull <model>
docker compose exec ollama ollama list
```

Copy a checkpoint into ComfyUI's persistent volume:

```sh
docker compose cp ./model.safetensors comfyui:/opt/comfyui/models/checkpoints/
```

| Volume | Contents |
| --- | --- |
| `genaimage_comfyui-models` | Checkpoints and other ComfyUI model files |
| `genaimage_comfyui-custom-nodes` | User-installed ComfyUI custom nodes |
| `genaimage_comfyui-input` | ComfyUI inputs |
| `genaimage_comfyui-output` | ComfyUI outputs |
| `genaimage_comfyui-user` | ComfyUI user data |
| `genaimage_ollama-models` | Pulled Ollama models |

`docker compose down` keeps volumes. `docker compose down --volumes` deletes them, including all model files and ComfyUI outputs.

## Configuration and connectivity

| Variable | Default | Meaning |
| --- | --- | --- |
| `BRIDGE_PORT` | `8190` | Bridge host and container port |
| `COMFYUI_PORT` | `8188` | ComfyUI host port |
| `OLLAMA_PORT` | `11434` | Ollama host port |

Compose sets the bridge's upstreams to `http://comfyui:8188` and `http://ollama:11434`. The bridge exposes them under `/comfyui` and `/ollama`; it does not transform or store requests. ComfyUI's `/ws` progress stream is relayed as well.

All host-published ports must remain bound to `127.0.0.1`. Do not expose these unauthenticated local services to a public or untrusted network.

## Operations

```sh
docker compose ps
docker compose logs -f bridge
docker compose logs -f comfyui
docker compose logs -f ollama
docker compose stop
docker compose down
git pull && docker compose up -d --build
```

Run the health check and test each connection:

```sh
curl http://127.0.0.1:8190/health
curl http://127.0.0.1:8190/comfyui/system_stats
curl http://127.0.0.1:8190/ollama/api/tags
```

The ComfyUI editor remains available directly at `http://127.0.0.1:8188`.
