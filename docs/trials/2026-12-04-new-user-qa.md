# New-user QA and UX session (2026-12-04)

A first-time user tests GenAImage on the local Compose stack (portal on
`http://127.0.0.1:8190`, ComfyUI on ROCm, Ollama) and reports issues as they
meet them. Each finding records what happened, the guided fix or workaround,
and the follow-up for the product.

Severity: **blocker** (cannot continue), **major** (wrong or misleading
result, workaround exists), **minor** (friction), **polish**.

## Findings

### 1. Lost on the dashboard; character-art workflow missing (blocker)

**Reported.** Goal: character concept art from text. The user opened the
dashboard and did not know what to do next.

**Found.**
- The running `genaimage:local` image was built on 2026-11-27, before epic 10
  merged. It lacks the character-art pack, the chat home and the character
  page. `GET /api/v1/workflows` lists only `text-to-image`, and
  `/api/v1/packs/...` returns 404.
- Nothing told the user the stack was out of date: health and the doctor were
  all `ok`, and neither the portal nor the doctor shows the build version or
  says that a newer workspace build exists.
- The dashboard describes service health and run counts, but it does not
  answer "what can I make, and where do I start?". The only call to action is
  "No runs yet. Go to Generate", which leads to the raw text-to-image form.

**Fix.** Rebuild and restart the stack: `docker compose up -d --build --wait`
(`.env` already sets `COMPOSE_FILE=compose.yaml:compose.rocm.yaml`). Then
start from the chat home (`#/`) or the character-art workflows.

**Follow-up.**
- Show the server version and build commit in the portal (footer or Settings)
  and in the doctor. Add a doctor check that warns when the bundled packs or
  the portal are older than expected.
- Give the dashboard, or the first page a user lands on, a goal-led start
  ("Create character art", "Generate from a prompt") that links to the right
  flow and names the workflows that are installed.

### 2. The assistant claimed a run it never submitted (blocker, guardrail)

**Reported.** An earlier chat says an image was generated; the user cannot
find it.

**Found** (conversation `68389a0b…`, on the stale build of finding 1).
- No run was submitted. The tool-call log holds three `propose_run` and three
  `submit_run` calls; every `submit_run` failed validation (`$.preset`
  errors). The assistant then wrote "The run has been successfully submitted"
  with no tool call, and when challenged it invented output folders
  (`outputs/`, `genaimage.png`).
- The assistant proposed checkpoint `vae-faster_2.ckpt`, which does not exist
  in ComfyUI (only `sd_xl_base_1.0.safetensors` does), and `propose_run`
  returned it as valid.
- The assistant replied in English to Italian input, and dropped the 2:3
  aspect ratio the user asked for, saying only "adjusted to valid
  parameters".

This breaks the rule "never represent a failed or unknown operation as a
successful run". Free assistant text is not checked against the tool record,
and the chat does not show which messages are backed by a real run.

**Fix.** None for the user beyond ignoring that conversation. Retest on the
rebuilt stack.

**Follow-up.**
- Render run outcomes only from tool results (a run card with ID, status and
  thumbnail), and flag or suppress assistant claims of submission that no
  successful tool call backs.
- Validate checkpoint and other model parameters against the ComfyUI model
  list in `propose_run`.
- When a requested value (aspect ratio) cannot be honoured, say so explicitly
  and offer the nearest layout preset.
- Reply in the user's language.

### 3. Setup "Test ComfyUI" always fails under Compose (major, bug)

**Reported.** Setup → Test ComfyUI returns `422`:
`comfyui.base_url: use a loopback URL for the settings API`.

**Found.** `SettingsUpdate::validate_http_endpoints`
(`crates/genaimage-core/src/config/settings.rs`) validates the URL being
probed with an empty allow-list, even when the URL is unchanged and comes from
the trusted environment (`GENAIMAGE_COMFYUI_URL=http://comfyui:8188`,
`GENAIMAGE_COMFYUI_ALLOWED_HOSTS=comfyui`). Under Compose the test can never
pass, although the doctor reports ComfyUI as reachable. The message tells the
user to change a setting that is correct.

**Fix.** Use Diagnostics (`#/diagnostics`), which runs the real checks.

**Follow-up.** Allow probing an unchanged URL whose host is in the configured
allow-list. Reword the error to explain the loopback rule and where the
allow-list lives.

### 4. Dashboard health is not readable at a glance (minor)

**Reported.** The dashboard does not show server state; everything is the
same colour.

**Found.** `.health-status` has a single style; `OK`, `Unavailable` and
`Not configured` look identical. The three unrecovered runs from 27 November
(`unknown_submission`, labelled "Needs reconciliation") are not highlighted as
needing action.

**Follow-up.** Colour and icon per status (not colour alone), an overall
"Ready to generate" or "Action needed" summary, and a call to action for
runs needing reconciliation.

### 5. Run detail is incomprehensible to a new user (major, UX)

**Reported.** Inspecting earlier runs, the user cannot tell what they are or
how they work.

**Found.** The runs are three completed and three `unknown_submission`
`text-to-image` runs from 26–27 November. The run detail page exposes
internal concepts (revision hashes, statuses such as "Needs reconciliation",
resolved workflow) without plain-language framing.

**Follow-up.** Lead with what the user cares about: the image, the prompt,
the model, when, and one clear status sentence with the next action
("ComfyUI may have received this request; Check again"). Move technical
provenance behind a "Details" disclosure. Add a short glossary for run,
workflow, preset and reconciliation.

### 6. Gallery images cannot be located, opened or deleted (major)

**Reported.** Three images in the gallery; the user does not know where they
are on disk, cannot navigate to them and cannot delete them.

**Found.**
- Outputs live in the Docker volume `genaimage_data` under `/data/runs/<run
  id>/`, which on the host is `/var/lib/docker/volumes/genaimage_data/_data`
  and is owned by root. The portal never shows a path.
- The API has no delete, hide or archive for outputs or runs. Keeping run
  records is a deliberate guardrail, but nothing lets the user tidy the
  gallery or remove an unwanted image file.

**Fix.** Copy the images out with
`docker cp genaimage-genaimage-1:/data/runs ./genaimage-runs`, or download
each image from the gallery.

**Follow-up.** Show the storage path and a download action per output; add a
bulk export. Add archive or hide that keeps provenance, and an explicit
delete of image files that records the deletion in the run history.
Consider a bind mount for outputs in `compose.yaml` so files are
user-visible.

### 7. The UI looks unpolished and is not intuitive (major, UX)

**Reported.** First impression: the UI is very ugly and not intuitive; so far
the experience has been very poor.

**Follow-up.** A visual design pass (type scale, spacing, colour, status
styles, empty states) and an information-architecture review of the
navigation for the main goal: make character art.

### 8. Model selection gives no hardware fit, capability, quality or speed (major, UX)

**Reported.** Model selection looks poor. Sites such as canirun.ai
(`/device/rx-9070-xt`) give better insight into what runs on the user's GPU.
It is not clear which installed models generate images and which only text,
nor at what quality and speed.

**Found.** The Models page lists LLM roles (text, vision) and ComfyUI
checkpoints in separate sections with no capability labels, no VRAM or size,
no fit for the detected GPU (the doctor already knows the RX 9070 XT), and no
expected speed or quality. Nothing says that checkpoints make images and LLMs
make text.

**Follow-up.** One model view grouped by what each model does (makes images,
writes prompts, reviews images). Show file size, an estimated VRAM need
against the detected GPU, and measured speed from the user's own runs (for
example seconds per image at a given size). Recommend, never auto-install:
suggest models that fit the hardware and link to where to get them.

### 9. Vision capability is guessed as "yes" (major, bug)

**Found while checking finding 8.** The doctor reports
`Model 'qwen3:8b' is available (tools: yes, vision: yes)` and uses it for the
vision role. Ollama's `/api/show` reports only
`completion, tools, thinking`. `list_models` in `crates/genaimage-llm`
defaults `supports_vision` (and `supports_tools`) to `true` when the
OpenAI-compatible listing is silent, instead of asking the Ollama capability
endpoint or reporting unknown. Output review will fail or misbehave, and the
doctor shows `ok` for a role that cannot work, against the rule that an
unknown capability stays unknown.

**Fix.** Pull a vision-capable model (for example `qwen2.5vl:7b`) on the
Models page and select it as the vision model.

**Follow-up.** Use the reported Ollama capabilities in listings and the
doctor; show unknown as unknown; make `llm.vision` fail when the chosen model
lacks vision.

### 10. Setup wizard cannot be completed under Compose (major)

**Reported.** Configuration cannot finish: "Not verified for these choices:
ComfyUI at http://comfyui:8188 was not tested. You can still save, but nothing
above has confirmed these work."

**Found.** `GET /api/v1/setup/status` reports `needs_setup: false`: setup is
already complete. The environment owns the endpoints and models, so the
wizard has nothing editable to save. The ComfyUI test always fails because of
finding 3, so the user sees a warning and no way to finish. The note that the
environment supplies the endpoints is easy to miss.

**Fix.** Nothing to do: setup is complete. Use Diagnostics to confirm.

**Follow-up.** Under Compose, open the wizard in a "configured by the
environment" state with a clear "You are ready, go to the chat" exit. Treat
the doctor result as verification, and fix finding 3.

### 11. No way to use a remote model with an API key (feature request, not urgent)

**Reported.** The user cannot enter an API key to use a non-local model.

**Found.** Settings has a write-only LLM API key field, but outbound
endpoints must be loopback or allow-listed private hosts; public endpoints
are refused by design (AGENTS.md, ADR 0001). A hosted model is therefore not
possible today.

**Follow-up.** A product decision, not a bug: write an ADR on an explicit,
opt-in remote LLM provider (clear labelling of what leaves the machine,
per-role choice, key handling), or state the local-only stance plainly in
the UI.

### 12. Chat-only generation never reaches a run (blocker)

**Reported.** After chatting with the agent for some time, nothing has been
generated, and Jobs shows nothing, so the user assumes nothing works.

**Found** (conversation `10b24faf…`, rebuilt stack, `qwen3:8b`).
- The assistant answers with long restatements and numbered menus ("reply 1,
  2, 3 or 4") instead of acting; the user had to say "I want to generate the
  image" four turns in.
- It created the character correctly (after one invalid `palette` field),
  then called `propose_run` with an invented workflow
  (`painterly-concept-art`, revision `1.0`, preset `painterly-concept`) and
  invented parameters (`prompt`, `aspect_ratio`, `cfg_scale`, `sampler`). It
  never called `list_workflows`, although `character-portrait` with the
  `portrait-2x3` layout is installed.
- The server answered "The workflow changed since you reviewed it."
  (`HarnessError::WorkflowChanged`) for a workflow that does not exist. The
  message is false and led the model further astray.
- Because no run was ever created, Jobs is correctly empty, but nothing in
  the chat or Jobs explains that no generation was attempted. The chat shows
  no tool-call status, so the user cannot tell talk from action.

**Fix.** Generate from the Generate page with `character-portrait`, layout
`portrait-2x3` and `sd_xl_base_1.0.safetensors`; or tell the assistant those
exact names.

**Follow-up.**
- Return "unknown workflow `X`; installed workflows are …" for an unknown ID,
  and keep `WorkflowChanged` for a real revision mismatch.
- Give the model the installed workflows, layouts and checkpoints in context
  (or force a lookup before `propose_run`), and steer it to propose a run as
  soon as the request is complete, instead of menus.
- Show tool activity and failures inline in the chat ("Proposal rejected:
  unknown workflow"), so the user sees what happened.
- Add assistant regression scenarios for this exact flow with a small local
  model, and state the minimum recommended text model in Models and the
  doctor.

### 13. Generated images ignore most of the character spec (blocker for the core flow)

**Reported.** The first two character images from the chat are "disgusting":
one is a red-faced old man with horns, the other a generic hooded figure with
an axe and baggy trousers.

**Found.**
- Run `run-1502c7f8…` used the prompt `Flann (Red) character portrait`, and
  nothing else. SDXL read "Red" literally. The assistant proposed it, and the
  preview did not warn that the spec was missing.
- The character spec the assistant saved has **no elements**: the user's
  detailed description (hair, eyes, earrings, skinny trousers, knee guards,
  skate shoes, chainmail, maul, proportions) was collapsed into a one-line
  `summary`. The mandatory/flexible split never happened.
- Run `run-4b4a4894…` was built from that summary plus palette hex codes
  (`Brick Red #B53A1C`), which diffusion models do not understand, and
  `front view`. The spec's `style_notes` and avoid-list were not used; the
  negative prompt is the template default.
- Base SDXL 1.0 is a general model and weak at stylised, painterly concept
  art; nothing in the product says so or suggests what would do better.

**Fix.** Put the mandatory elements into the spec (character page, or ask the
assistant to add each element as mandatory), then regenerate. Or use
Generate with a hand-written prompt of about 60 words, several seeds, and
pick the best. A painterly SDXL fine-tune would improve quality; choosing and
installing it is the user's decision.

**Follow-up.**
- The assistant must turn a detailed description into spec elements, marked
  mandatory, flexible or unspecified, and show them for confirmation before
  saving.
- The prompt template must use the elements, style notes and avoid-list; turn
  palette entries into colour words, never hex codes; and fit the prompt to
  the text encoder's token limit, saying what was left out instead of
  truncating silently.
- The run preview should show which spec elements the prompt covers, and
  warn when a character run carries almost none of them.
- Default to a small seed batch (for example four) for character art, so the
  user picks rather than accepts one roll.
- Spec review (vision) after generation, once a vision model is available
  (finding 9).

### 14. No help getting better models (major)

**Reported.** GenAImage should at least offer to install suitable models.
The third image, made with the Generate page, a hand-written prompt and SDXL
base, is still far from the character: wrong build, shorts, backpack, a
stick instead of a maul.

**Found.** The rule "never silently install" became "never help": the product
neither recommends nor offers to fetch a checkpoint suited to painterly
concept art or to the user's GPU, nor a stronger text model for tool use.
SDXL base with CLIP prompt adherence cannot reliably hold a detailed spec.

**Follow-up.** Recommend models for the user's goal and hardware, and offer
a download that runs only after explicit confirmation (name, source,
licence, size), with progress, as LLM pulls already do. Never substitute.

### 15. User verdict: the assistant feels useless (blocker for the product)

**Reported.** "If I have to use Generate, the assistant feature is
completely useless; I might as well use ComfyUI." The user is close to
abandoning the project.

**Assessment.** The backend works: runs, provenance, confirmation and
reconciliation behave correctly, and ComfyUI alone would give the same image
quality from the same model. What fails is the product promise: description
in, recognisable character out, through chat. Three causes: a small local
text model is trusted with open-ended tool use (findings 2 and 12); the spec
is lost between chat and prompt (finding 13); the default image model is not
fit for the target style (finding 14). The UI then hides these failures
instead of explaining them (findings 4–7).

## Summary for the improvement epic

**Score: 3/10.** In about two hours the user did not get a recognisable image
of their character. The chat produced no usable run, and the Generate page with
hand-written prompts gave weak results from SDXL base.

**What works:** the backend. Runs, provenance, confirmations, reconciliation,
packs, checkpoint profiles, character specs, the Compose stack and the doctor
all behaved correctly.

**What fails:** the product promise, "describe it in natural language and get
precise settings and a recognisable image". There are three causes:

- A small local model drives an open tool loop with no catalogue in context
  (findings 2 and 12).
- The spec is lost between the chat and the prompt (finding 13).
- The default image model is not fit for the target style, and nothing helps
  the user find a better one (finding 14).

The portal then hides these failures instead of explaining them (findings
4–7).

The follow-ups are tracked in epic #192, **Make GenAImage work for people**.
It ends with a hard exit gate. From the same description, using the chat only,
a new user must get at least one recognisable image out of four in under 10
minutes, and must rate their satisfaction at least 7/10.

| Finding | Issue |
| --- | --- |
| 1 Stale build, lost on the dashboard | #201, #204 |
| 2 Claimed a run it never submitted | #193, #196, #200 |
| 3 Setup "Test ComfyUI" fails under Compose | #194 |
| 4 Dashboard health not readable | #203, #204 |
| 5 Run detail incomprehensible | #205 |
| 6 Gallery cannot be located or managed | #207 |
| 7 UI unpolished and unintuitive | #203, #204 |
| 8 Model selection lacks fit, capability, speed | #202, #206 |
| 9 Vision capability guessed | #193, #202 |
| 10 Setup wizard cannot be completed | #194 |
| 11 No remote model with an API key | #208, #209 |
| 12 Chat never reaches a run | #193, #196, #199, #200 |
| 13 Images ignore the character spec | #196, #197, #198, #199 |
| 14 No help getting better models | #206 |
| 15 The assistant feels useless | #195, #210 |
