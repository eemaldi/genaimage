# Troubleshooting

## Doctor checks

`genaimage doctor` (also `GET /api/v1/doctor`) reports one check per id below.
Each check that is not `ok` carries a `fix`; `skipped` means the check was not
run because an optional service is not configured or a check it depends on
failed. Fix the first failing check and run `doctor` again.

| Id | What it checks | Typical fix |
| --- | --- | --- |
| `server` | The GenAImage server answers. | `genaimage serve`; pass `--server` or set `GENAIMAGE_SERVER` for another address. |
| `config` | Endpoint settings are valid and no saved setting awaits a restart. | Correct the setting on the Settings page, then restart `genaimage serve`. |
| `comfyui.reachable` | ComfyUI answers `/system_stats` within two seconds. | Start ComfyUI and check `comfyui.base_url`. |
| `comfyui.version` | ComfyUI reports an exact `major.minor.patch` release of 0.3.57 or later (single-job cancellation); pre-release or four-part versions are unrecognised and warn. | Update ComfyUI. |
| `comfyui.object_info` | `/object_info` returns the node classes. | Check the ComfyUI console for failing custom nodes; wait for it to finish loading. |
| `workflows.nodes` | Every node `class_type` of each workflow exists in ComfyUI. Output lists up to ten missing classes per workflow. Workflows that cannot be loaded, or lie beyond the first 200, are counted and warned about, never skipped silently. | Install the custom nodes yourself, restart ComfyUI. |
| `packs.requirements` | Every pack that declares requirements has its node classes and models in ComfyUI, using the same function as `genaimage packs validate`. Missing items are listed per pack (`error` when every such pack is affected, otherwise `warning`). A model folder GenAImage cannot check, and pack file or workflow problems (missing or rejected declared files, duplicated workflow IDs), are a `warning`, never `ok`; they are reported even when `/object_info` is unknown, which only skips the node and model part. Skipped when `/object_info` is unknown and there is nothing else to report. | Install the missing nodes and models in ComfyUI yourself; repair or remove broken packs ([packs](packs.md)). |
| `llm.reachable` | The model listing answers. Skipped if `llm.base_url` is empty (the assistant is optional). | Start the LLM server; check `llm.base_url` and `llm.api_key`. |
| `llm.text` | `llm.text_model` is served and supports tools. The summary reports tools and vision as `yes`, `no` or `unknown`: `yes` or `no` comes from a `[llm.capabilities."<model>"]` override, Ollama's `/api/show` `capabilities` or an explicit `supports_*` field in `/models`; with no evidence it is `unknown`, never `yes`. A model reported as lacking tools is a warning. | Set `llm.text_model`; declare `tools = true` under `[llm.capabilities."<model>"]` if needed. |
| `llm.vision` | `llm.vision_model` is served and accepts images. Skipped if unset. A model the server reports as `vision: no` is an error; `unknown` stays `ok` because the runtime cannot tell. | Set `llm.vision_model`; declare `vision = true` under `[llm.capabilities."<model>"]` if needed. |
| `llm.context` | The context window the provider will use for `llm.text_model` holds the assistant's first turn (the system prompt in use, including an edited `system.md`, plus every registered tool schema, estimated with the same function that refuses oversize requests, plus 2048 tokens for the answer). `ok` when it fits: a declared `llm.context_window`, or an Ollama window sized to each request up to 32768 tokens or the model's maximum. `warning` when the window is unknown (not Ollama and `llm.context_window` unset), because a server with a smaller window truncates silently, or when Ollama does not report the model's maximum (GenAImage then caps the window it sizes at 32768). `error` when the window is too small, or `llm.context_window` exceeds the model's maximum. Skipped when the text model is not usable. | Set `llm.context_window` to the context length the server loads the model with (for example `--ctx-size` in llama.cpp), raise it together with the server's own setting, or choose a larger-context `llm.text_model`; then restart `genaimage serve`. |
| `gpu` | ComfyUI reports a GPU device in `/system_stats`. A CPU-only ComfyUI, such as the default Compose stack, is a warning, not an error. | Install a GPU build of PyTorch and do not start ComfyUI with `--cpu`; under Compose pick an accelerator ([Compose](compose.md#accelerators)). |
| `disk` | Free space for `paths.runs`: warning under 5 GiB, error under 512 MiB. | Free space or move `paths.runs` to a larger disk. |
| `ports` | The server, ComfyUI and the LLM use different addresses, and the ComfyUI address answers like ComfyUI. | Give each service its own port. |
| `event_sinks` | Every `[[sinks]]` entry is running and delivering. `ok` when none is configured; `warning` when a sink is retrying an event, or has dropped, dead-lettered, failed or resynchronised events since the server started; `error` when a sink is not running, its task stopped, or its last three deliveries failed. The items list each sink with its counters (including retries), whether it is retrying, and its last redacted error with the time. | Fix the endpoint or path named in the item, read the dead-letter log (see [event sinks](configuration.md#event-sinks)), and restart the server to reset the counters. |
| `assistant_prompts` | Each editable assistant prompt template under `assistant/prompts` in the data directory is the current default, missing, or an older default awaiting its automatic upgrade. `warning` lists each template you have edited with its path, its stored SHA-256 and the current default's SHA-256, because newer default instructions do not reach an edited file; `error` when the prompts directory is not a regular directory inside the data directory. | See [adopting new prompt instructions](#adopting-new-assistant-prompt-instructions). |
| `build` | Informational, always `ok`: the version, git commit and commit date of the running binary, the same values as `GET /api/v1/health` (`build`), the portal footer and `genaimage --version`. A value is `unknown` when the build had no git metadata. | Compare the commit with your checkout; see [updating](compose.md#updating). |

The portal shows the same report on the Diagnostics page (`#/diagnostics`).
Doctor only contacts the endpoints in your configuration and never prints the
LLM API key.

The sections below cover the most common causes. Exit code `6` from `doctor`
means at least one check is an `error`; warnings and skipped checks exit `0`.

## Adopting new assistant prompt instructions

Prompt templates live in `assistant/prompts/<name>.md` in the data directory.
GenAImage replaces a template only when it is an unmodified older default; the
old text is kept as `<name>.md.previous` (an older `.previous` that you wrote
yourself is moved to `<name>.md.previous.<hash prefix>`, never overwritten).
A template you have edited is never changed, so the `assistant_prompts` doctor
check warns when it differs from the current default.

To adopt the new instructions after editing a template:

1. Stop `genaimage serve` or wait until no assistant request is running.
2. Move your edited file aside, for example
   `mv system.md system.md.mine`, and keep it outside the prompts directory if
   you want a clean listing.
3. Use the template again (for the system prompt, send an assistant message):
   the loader finds the file missing and writes the current default. `doctor`
   only inspects and never writes.
4. Compare `system.md.mine` with the new `system.md` and re-apply your changes.

The doctor warning shows both hashes; the stored hash matches `sha256sum` of
your file. If an upgrade fails, the error names the file and what was already
written. The doctor warns beforehand when a `.previous` path is a directory or
symlink. If you edit a template at the moment it is upgraded, your edit is
kept as `<name>.md.previous` and the doctor warns about it: re-apply it to the
new file, then move the `.previous` file away. Fix the cause of a failure and
load again.

## `doctor` cannot connect

When the server is not running, `doctor` still prints a report: `server` is an
error and every other check is skipped. If `ports` is also an error, another
program owns the server port. Find it (for example `lsof -i :3000` or
`netstat -ano`), stop it, or choose another `server.port` and pass `--server`.

Confirm that ComfyUI is running independently and that `genaimage.toml` points
to its HTTP URL. If ComfyUI's port changed, update `[comfyui]`.
Loopback hosts are allowed; private or Compose hosts must be explicitly listed
in `comfyui.allowed_hosts` and resolve only to private or loopback addresses.

## Workflow is identified as a UI export

The file contains a ComfyUI editor graph (`nodes` and `links`) rather than its
API graph. In ComfyUI developer mode, use the API-format export and keep the
result unmodified beside the GenAImage manifest.

## A node type is unavailable

The local `/object_info` response does not list the `class_type` named in the
workflow. Install/configure the needed custom node in ComfyUI separately, then
restart ComfyUI and retry validation. The harness never installs a node for you.

## A required parameter is missing

Run:

```bash
genaimage workflow inspect <ID> --json
```

Provide every parameter marked required through a preset or `--set NAME=JSON`.
The CLI displays the targeted node/input, type, default, and allowed range.

## A run is `unknown_submission`

Do not resubmit immediately. The HTTP request may have reached ComfyUI even
though the harness did not receive a response:

```bash
genaimage jobs reconcile <run-id>
genaimage jobs show <run-id>
```

Check the reconciliation `outcome`, not just the run status:

- `active`: the prompt was found pending or running. Keep tracking the original run.
- `terminal`: the run has ended. Check its status and outputs.
- `in_progress_elsewhere`: the original submission is still in progress. Wait before checking again.
- `still_ambiguous`: the evidence is inconclusive. If `settles_at` is shown,
  wait until then before reconciling again; otherwise investigate ComfyUI.
- `not_found`: the prompt was absent from queue and history after the settle
  window. ComfyUI cannot prove absence, so very late admission is still
  possible and another submission could cause duplicate generation. The original record stays
  `unknown_submission`. If you decide to submit again, review the parameters
  and confirm a separate run in Jobs when server-side rerun is available.
  GenAImage does not retry automatically.

## A run is `lost`

ComfyUI keeps its queue and history in memory, so a restart or crash (for
example a GPU fault) forgets every prompt. When ComfyUI answers again and has
neither queued nor recorded a run's prompt, GenAImage settles the run as `lost`
and says so in `error` and a `run_lost` event, with a `lost_reason`:
`prompt_absent`, or `cancellation_unconfirmed` if you had asked to cancel it
(it is then still not `cancelled`). A cleared or pruned ComfyUI history looks
the same as a restart. The outcome is unknown: files may exist in ComfyUI's
output directory that GenAImage did not record, and it never resubmits. Check ComfyUI's logs for the cause, then re-run only if you still
want the image (`genaimage jobs show <run-id>`, then submit again or use the
portal's re-run). A late result for a lost run is not adopted.

### Downgrading after a run was lost

`lost` is stored as a run status, with the reason in a column added by schema
version 19. An older GenAImage binary refuses a database at schema 19, and one
that does read the status fails on `lost`. Before downgrading, back up the
database; there is no downgrade migration.

## A run is stuck after restart

While ComfyUI is down or unreadable the monitor keeps the run as it was,
records `backend_unreachable` once and retries with back-off of up to 30
seconds. When ComfyUI answers it records `backend_recovered` and carries on, or
settles the run as `lost` if ComfyUI no longer holds it. A run on a reachable
ComfyUI that never resolves is polled without a time bound. After 15 minutes
without an answer the monitor records `monitor_stopped` and ends without
settling the run. Once ComfyUI is back, use `jobs reconcile` to compare
persisted prompt/client IDs with ComfyUI queue and history. A WebSocket failure
is recoverable while HTTP reconciliation remains available, and the event is
kept in the run history.

## A legacy workflow is missing from the list

`workflow list` shows discovery diagnostics with the catalogue and still
lists valid workflows. Upgrade a version 1 sidecar as described in the
[manifest guide](workflow-manifest.md#upgrading-from-version-1), then run
`workflow validate <ID>` again. If an invalid sidecar shares an ID with a
valid one, repair it or move it out of the server’s workflow directory before
using that ID. See the [CLI reference](cli.md).

The obsolete `paths.characters` setting is rejected. Remove it; this does not
change the state database or existing run manifests. See the [setup guide](setup.md)
for migrating old profiles and data paths.

## HTTP 421 (misdirected request)

The server accepts only a loopback `Host` that carries its real listener port.
Opening it through a remapped port, a reverse proxy or a non-loopback name
returns 421. Under Compose the host and container ports must be equal; set
`GENAIMAGE_PORT` (it sets both sides) instead of remapping `8190:<other>`, and
publish on `127.0.0.1` only. See [setup](setup.md#container).

## Compose and ROCm

- **ComfyUI exits with `COMFYUI_REQUIRE_GPU=1 but torch sees no GPU`.** The GPU
  variants never fall back to the CPU. Check `docker compose logs comfyui`, the
  `COMPOSE_FILE` line in `.env` and that `/dev/kfd` and `/dev/dri` exist (AMD)
  or the NVIDIA Container Toolkit is installed.
- **`libatomic` errors in the ComfyUI container.** The repository's ComfyUI
  image installs `libatomic1`; rebuild with `docker compose build comfyui`
  rather than using an older or third-party image.
- **ROCm permission errors on `/dev/kfd`.** Set `VIDEO_GID` and `RENDER_GID` in
  `.env` to the numeric IDs from `getent group video render`; the defaults (44
  and 992) are not the same on every host.
- **Two GPUs (an integrated and a discrete card).** ComfyUI uses `cuda:0`, and
  the `gpu` check lists both devices. Compare `vram_total` in
  `curl -s http://127.0.0.1:8188/system_stats`. To hide one, pass
  `HIP_VISIBLE_DEVICES` through your own override file; Compose does not
  forward `.env` values into containers by itself.
- **A model variable stays empty or cannot be changed.** An empty
  `GENAIMAGE_LLM_TEXT_MODEL=` in `.env` is still "set", which locks the setting
  to empty and makes it read-only in the portal. Remove the line or comment it
  out instead, then `docker compose up -d --wait genaimage`.
- **The portal says a model or checkpoint is missing.** Nothing is downloaded
  for you. See [models](models.md) and the Models page (`#/models`).
- **A saved setting has no effect.** Most settings apply after a restart; see
  the [configuration reference](configuration.md#keys).

## A bundled workflow is unavailable after upgrading

The bundled `text-to-image` workflow moved from `workflows/comfyui/text-to-image`
to the `core` pack in `workflows/packs/core`. If your user root still has a copy
with the same ID, the ID is declared twice and every route answers `409`
(`urn:genaimage:problem:workflow-ambiguous`), naming both sources; the
workflow list shows `available: false`. Remove your copy, or change its `id`.
See [packs](packs.md#upgrading-from-a-release-without-packs).
