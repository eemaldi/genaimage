# GenAImage Bridge

GenAImage Bridge is a small, local-only connection point for [ComfyUI](https://github.com/comfyanonymous/ComfyUI) and [Ollama](https://ollama.com/). It has no GenAImage web app, workflow system, job database or model chooser. ComfyUI owns image generation; Ollama owns local language models.

The bridge gives both services one loopback HTTP origin:

- `http://127.0.0.1:8190/comfyui/...` forwards to ComfyUI.
- `http://127.0.0.1:8190/ollama/...` forwards to Ollama.
- `ws://127.0.0.1:8190/comfyui/ws?...` forwards ComfyUI progress events.

Requests and responses pass through without changing prompts, workflow JSON, model names or settings. The bridge does not install models or custom nodes, retain runs, or send requests to public services.

## Start the stack

Needs Docker with Compose. The default stack runs ComfyUI on CPU:

```sh
cp .env.example .env
docker compose up -d --build
```

Check the bridge:

```sh
curl http://127.0.0.1:8190/
curl http://127.0.0.1:8190/health
```

The root response lists the two forwarded service roots. ComfyUI and Ollama remain available directly on `127.0.0.1:8188` and `127.0.0.1:11434` for software that needs their native origins.

For NVIDIA or AMD ROCm, select the matching override in `.env`; see [Docker Compose](docs/compose.md#accelerators).

## Add local models

Pull an Ollama model only when you choose it:

```sh
docker compose exec ollama ollama pull <model>
curl http://127.0.0.1:8190/ollama/api/tags
```

Add a ComfyUI checkpoint to its persistent model volume:

```sh
docker compose cp ./model.safetensors comfyui:/opt/comfyui/models/checkpoints/
```

Model weights and custom nodes are external to this repository. Check the model's licence and install only the nodes your ComfyUI workflows require.

## Use the APIs

Submit a ComfyUI API-format prompt without converting it into a GenAImage manifest:

```sh
curl --fail-with-body \
  -H 'Content-Type: application/json' \
  --data-binary @prompt-api.json \
  http://127.0.0.1:8190/comfyui/prompt
```

Call Ollama's native API through the same origin:

```sh
curl --fail-with-body \
  -H 'Content-Type: application/json' \
  -d '{"model":"<model>","prompt":"Describe this image prompt","stream":false}' \
  http://127.0.0.1:8190/ollama/api/generate
```

The bridge also forwards ComfyUI's `/ws` WebSocket endpoint, including its query string, so clients can observe generation progress. Use ComfyUI's own interface at `http://127.0.0.1:8188` when you want its visual workflow editor.

## Run the bridge without Compose

With Rust 1.80 or newer:

```sh
cargo run -p genaimage-bridge
```

The standalone bridge defaults to `127.0.0.1:8190`, ComfyUI at `127.0.0.1:8188`, and Ollama at `127.0.0.1:11434`. Override these with `BRIDGE_HOST`, `BRIDGE_PORT`, `BRIDGE_COMFYUI_URL`, and `BRIDGE_OLLAMA_URL`. Target URLs must be loopback or the matching Compose service host (`comfyui` / `ollama`); redirects are not followed.

See [Docker Compose](docs/compose.md), [architecture](docs/architecture.md), and [ADR 0001](docs/adr/0001-target-architecture.md).
