# Bridge architecture

GenAImage Bridge is a headless HTTP and WebSocket reverse proxy. ComfyUI remains the image-generation runtime; Ollama remains the local language-model runtime. The bridge adds one loopback origin for clients that want to reach both.

## Routes

| Bridge route | Upstream | Behaviour |
| --- | --- | --- |
| `GET /` | — | Returns the bridge status and service route prefixes. |
| `GET /health` | — | Liveness check; does not claim that either upstream is ready. |
| `/comfyui/{path}` (and `/comfyui`) | ComfyUI HTTP API | Streams bodies and preserves status, method, path, query, and end-to-end headers; removes hop-by-hop headers. |
| `/comfyui/ws` | ComfyUI `/ws` | Relays WebSocket messages in both directions. |
| `/ollama/{path}` (and `/ollama`) | Ollama HTTP API | Streams bodies and preserves status, method, path, query, and end-to-end headers; removes hop-by-hop headers. |

Service prefixes are `/comfyui` and `/ollama`. The prefix is removed before forwarding. For example, `POST /ollama/api/generate` reaches Ollama's `/api/generate`.

The bridge owns no workflow format, model registry, generation state, persistent data, or model selection. Callers send ComfyUI API-format JSON and Ollama API requests directly. This avoids silently rewriting or choosing values on the user's behalf.

## Local-network boundary

The listener defaults to `127.0.0.1`. It refuses non-loopback binds unless `GENAIMAGE_CONTAINER=1` and the configured host is an unspecified address; Compose publishes the bridge only on `127.0.0.1`. Upstream URLs must use loopback or their expected Compose service host. HTTP redirects are disabled, and credentials, query strings, and fragments are not accepted in upstream base URLs.

No request body, prompt, model name, query string, or authorization header is logged. Upstream connection errors return `502 Bad Gateway`.
