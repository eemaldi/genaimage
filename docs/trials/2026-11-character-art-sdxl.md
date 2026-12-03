# Character art trial on real hardware (SDXL base, qwen3:8b)

Trial of the guided character-art and chat-only journey (issue 169, epic 10)
on a real GPU, real checkpoint and a real local LLM. Everything was driven
through the portal assistant chat in a headless Chromium browser, with every
card confirmed as a user would. CI uses fakes; this document records what the
fakes could not show.

## Environment

| Part | Detail |
| --- | --- |
| Host | Linux x86-64, 32 GB RAM |
| GPU | AMD Radeon (gfx1201 per ComfyUI), 16 GB VRAM, ROCm 7.2 |
| ComfyUI | 0.46.0 in a container, PyTorch attention, default launch flags |
| Checkpoint | `sd_xl_base_1.0.safetensors` (the only one installed) |
| LLM | Ollama, OpenAI-compatible `/v1`, text model `qwen3:8b` (8.2B, Q4_K_M) |
| Vision model | none configured |
| GenAImage | release build of this branch, own port, fresh state directory, `character-art` pack |

No model, node or weight was installed, pulled or replaced.

## Journey

Every step is natural language in the chat. Qwen3:8b needed explicit
steering (see "qwen3:8b behaviour"); the cards below are the ones the user
confirmed.

| Step | Result |
| --- | --- |
| 1. Create a character from a precise spec | Worked after two schema-invalid attempts (the model used `mandatory` as an element category). The model corrected itself from the error. The compact card showed the full spec, and "Create" wrote version 1. |
| 2. Portrait (character-portrait, Portrait 2:3, sdxl-base) | Needed four prompts to reach a reviewable card: the model first answered in prose with an invented seed, then looped on `propose_run` because it kept the checkpoint outside `parameters`. The final card showed every value with its source (steps, cfg, sampler and scheduler from the profile, width and height from the preset). Result: a painterly, loose concept study that matches the intent. |
| 3. Four variations | `submit_variations` with count 4. The card listed the four server-generated seeds. All four completed and are consistent, single-figure, painterly studies. |
| 4. Approve one | `decide_output` card on one variation; approval recorded against spec version 1. |
| 5. Rerun with a change ("make the coat darker") | Failed twice because of a harness bug (fixed, see below), then produced a card whose diff showed only the prompt. One attempt was lost to a ComfyUI GPU fault; a second, deliberately confirmed attempt completed. The coat is visibly darker. |
| 6. Turnaround sheet | Worked on the second attempt (the model guessed the workflow revision and put `seed` at the top level on the first). Painterly and consistent in costume, but the sheet shows five figures, not three (template wording tightened to "exactly three full-length figures in a row" by #185). |
| 7. Inpaint with attached images | Feasible. The approved output was downloaded, a head mask was drawn with PIL, and both were attached in the chat. The model used the two upload IDs exactly and the card listed them. Result: the teal bandana was repainted cleanly inside the mask only. One attempt was lost to a GPU fault; the second completed. Sketch-to-image was not tried. |
| 8. Spec review with no vision model | The tool refused honestly: `vision review unavailable: assistant Vision role is not configured: llm.vision_model is empty`. No fallback to the text model happened in the harness. The text model then wrote its own "manual review" of an image it cannot see, with invented ticks (see bug 4, fixed in the prompt). |

## Timings

| Operation | Time |
| --- | --- |
| Portrait 832x1248, 30 steps, first run (cold) | about 21 s |
| Portrait, warm, per image (four queued variations) | about 7 to 8 s |
| Turnaround 1536x768, 30 steps | about 20 s |
| Inpaint 832x1248, 30 steps, first run after a ComfyUI restart | about 26 s |
| Rerun after a ComfyUI restart | about 18 s |
| qwen3:8b turn, 24 tools plus system prompt | median 15 s, range 6 to 28 s |
| Prompt size sent to the LLM | at least 5,600 tokens on the first turn |

## Tuning

The `sdxl-base` profile (30 steps, cfg 7.0, `dpmpp_2m`, `karras`) and the
Portrait 2:3 layout (832x1248) produced usable, painterly output on the first
try, and the concept-art template wording produced the "painterly, unfinished
concept art" look without change. No profile, layout or template was changed:
there is no measured improvement to justify a new revision.

Candidate, not applied and not validated: the turnaround sheet produced five
figures at 1536x768. Wording such as "character model sheet with exactly three
full-length figures in a row: front view, side view, back view" is the first
thing to try. Validation was blocked: after the inpaint run ComfyUI crashed on
every attempt (see below), so the A/B comparison could not be run. The tests in
`crates/genaimage-core/tests/character_art.rs` pin the current template text,
so changing it is a deliberate edit of both.

## qwen3:8b behaviour

- Ollama's default context is 4,096 tokens. The assistant sends about 5,600
  tokens on the first turn (24 tool schemas, about 21 KB, plus the system
  prompt). Ollama silently truncates: its reported prompt size was 2,050. At
  that size qwen3:8b chose `update_character_spec` instead of `create_character`
  and once printed the tool call as text. The same request with a 16,384 token
  context chose `create_character` correctly. The `/v1` endpoint cannot set the
  context, so the trial put a small local shim in front of Ollama that called
  the native API with `num_ctx` 16384. Without a larger Ollama context
  (`OLLAMA_CONTEXT_LENGTH`) the assistant is unreliable with this model.
- Even at 16,384, one conversation for the whole journey grew to the limit
  (median 16,000 prompt tokens). Use a new conversation per phase.
- It tends to answer in prose rather than call tools, to skip `inspect_workflow`
  and `get_character_spec`, to invent seeds and workflow revisions, and to put
  run values at the top level of the tool arguments. It recovers when told which
  tool to call and what the error says.
- It copies profile values (steps, sampler) into `parameters`, which makes the
  card label them `user` instead of `checkpoint_profile` unless told to leave
  them to the profile.
- After a tool failure it often explains the error to the user instead of
  retrying. It addresses the user as if they wrote the failing call.
- The portal renders the model's markdown, which turns `snake_case` tool names
  into emphasised words in some messages.

## Bugs found

1. Fixed: `rerun_with_changes` failed with "required parameter 'checkpoint'
   has no value" (and then 'prompt') for any source run that used a checkpoint
   profile and whose workflow has required parameters with no default, which is
   the case for every character-art workflow. The baseline binding removed or
   lacked those values. Regression test:
   `a_rerun_carries_required_values_that_have_no_workflow_default`.
2. Fixed: the `propose_run` error for a missing checkpoint did not say where
   the value goes. It now says to set `parameters.<name>`, and the run tool
   descriptions say that every workflow value belongs inside `parameters` and
   that `workflow_revision` comes from `inspect_workflow` for the same workflow.
   (A schema `description` keyword is rejected by the tool-schema validator, so
   the text lives in the tool description.)
3. Not fixed, environmental: ComfyUI crashed with an AMD GPU memory access
   fault ("Page not present") while loading the VAE after sampling, three
   times during the journey and on every attempt afterwards (container restarts
   by its health check; exit code 0, no out-of-memory). The affected runs stay
   `running` or `queued` in GenAImage, with a warning in the server log
   ("Run monitoring stopped; reconcile to refresh the state"), and
   `jobs reconcile` reports "still ambiguous", which is honest. `run --wait`
   blocked for its full timeout. Not a GenAImage defect, but see the
   recommendations. The stuck runs are addressed by #184: such runs now settle
   as `lost`, and the monitor backs off instead of stopping. Try `--fp32-vae` or `--bf16-vae`, or a different ROCm
   build, on the ComfyUI side.
4. Fixed: after the honest vision refusal, the text model produced a full
   fabricated review of the image. The system prompt now says it cannot see
   images and must stop when a review tool reports the vision role unavailable.
   The new prompt hash is appended to `DEFAULT_HASH_HISTORY`. Models other than
   qwen3:8b are untested, so this reduces the risk but is not a guarantee.
5. Fixed by #185 (the doctor now reports `unknown` without evidence, and uses Ollama `/api/show` capabilities): the doctor reported "Model 'qwen3:8b' is available (tools: yes,
   vision: yes)" while the text model is a text-only model. The capability probe
   comes from Ollama's metadata, which this model reports incorrectly.
   Not harmful here (no vision role is configured) but it is misleading.
6. Not fixed: the confirmation card shows uploads only as `sha256:` IDs, so
   the user cannot see which attached image is the source and which the mask.

## Recommendations

1. Make the context limit a first-class setup check. The doctor and setup
   wizard should read Ollama's loaded context (`/api/ps` `context_length`) and
   warn when it is below the assistant's prompt size, and `docs/setup.md`
   should document `OLLAMA_CONTEXT_LENGTH` (at least 8,192, 16,384 preferred).
2. Reduce the assistant payload for small models: send only the tools a phase
   needs (characters, generation, review) rather than all 24, and shorten tool
   descriptions. Prompt size, not model quality, drove the worst failures.
3. Make the run monitor give up cleanly when ComfyUI disappears: mark the run
   as needing reconciliation (a distinct state) instead of leaving `running`,
   and let `run --wait` return as soon as the monitor stops.
4. Show image thumbnails and roles on the confirmation card for uploads.
5. Re-run the turnaround A/B and the wording candidate above once the GPU is
   stable, and add a small live regression that submits the portrait and rerun
   against real ComfyUI under `GENAIMAGE_LIVE_*` opt-in flags.
6. For a real user journey, recommend a larger text model or a hosted
   OpenAI-compatible model that follows tool schemas more reliably; qwen3:8b
   works but needs the steering described above.
