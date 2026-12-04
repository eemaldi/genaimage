# Testing

GenAImage tests use no real models by default. Run the complete repository checks with:

```bash
python3 scripts/ci_check.py
```

The script checks documentation links and skill mirrors, generated API types,
portal linting and tests, the Rust workspace formatting and Clippy checks, Rust
tests, and the Python helper tests. The assistant regression scenarios are in
the normal `genaimage-server` test suite and therefore run as part of the
workspace `cargo test` command.

For a focused API-only run:

```bash
cargo test -p genaimage-server --test assistant_scenarios --no-default-features
```

## Fake services and scenario harness

`crates/genaimage-test-support` supplies the loopback `FakeLlmServer` and fake
ComfyUI server used by the integration tests. `FakeLlmServer` scripts OpenAI
-compatible streamed text, tool-call deltas, delays, hangs and provider errors.
The fake ComfyUI records exact graph submissions and controls queue, history,
completion and failure states. Every server listens on an ephemeral loopback
port and is stopped with its test fixture.

`crates/genaimage-server/tests/assistant_scenarios.rs` adds a small declarative
harness. A scenario is an ordered list of steps such as a user message and its
scripted model turns, a preview, a confirmation decision, a backend completion
or a stream cancellation. Each step declares the exact SSE event sequence and
terminal state. The final declaration lists the expected persisted message
roles and statuses, audit rows, ComfyUI submission count and durable run count.

To add a scenario:

1. Start `ScenarioHarness` for the required tool-capability state.
2. Use `ModelTurn::Tool` or `ModelTurn::Text` to script each model response.
3. Add `Step` entries for user, preview, confirm, edit, reject or cancel actions.
4. Declare every SSE event in order, including `done`, `error` or
   `awaiting_confirmation`.
5. Declare the final messages, audit decisions and exact submission/run counts.
6. Keep the scenario deterministic and under the suite's roughly ten-second
   budget; do not wait for real models or ComfyUI.

The current scripted scenarios cover:

- multi-step `list_workflows`, `inspect_workflow`, `propose_run`,
  `submit_run`, confirmation and `run_status` use;
- invalid arguments returned to the model without invocation;
- confirmation rejection without a run;
- the tool-loop guard;
- editing after a fresh preview token;
- refusal of a stale preview token while the confirmation remains pending;
- double confirmation creating one run;
- cancellation during an active stream;
- a clear preflight error for a text model without tool support;
- the generation tools (`assistant_generation_tools.rs`): a fake-LLM chat that
  reads a character spec to `complete: true`, inspects `character-portrait`,
  proposes it with the `portrait-2x3` layout, the `sdxl-base` profile (with its
  revision) and the character link, then pauses at `submit_run`, and after the
  decision submits one run whose provenance records the profile revision and the
  spec version; plus direct tests that every preview value carries its source,
  a profile without a revision is rejected, a profile changed after review is a
  409 at decision time with nothing submitted, an unknown character is refused
  before submission, a repeated confirmation ID gives one run, a recorded
  failure is an error, an interrupted invocation settles as `outcome_unknown`
  and is never replayed, and `cancel_run` on a queued run, a running run, a
  finished run and an unknown run; a chat-submitted run monitored to completion
  without `run_status`, and the resync scan (`events().invalidate()`) that finds
  a queued run no event announced; the variation and changed-copy tools:
  `submit_variations` (the preview lists every item, the seeds that run are
  exactly the derived seeds shown, exact `u64`, `2.0` and `-0.0` values, the 16
  item cap and each malformed sweep, one batch per confirmation ID and a replay
  that still answers after the workflow changed, a partial batch as an error
  naming every run written, `outcome_unknown` naming the batch, and a profile
  changed after review as a 409) and `rerun_with_changes` (the exact diff, the
  pins carried, refusal after the workflow or profile changed, a different
  character link, no-op and unknown-parameter refusals, an image that must be
  attached here while the source's own image is carried, one run per
  confirmation ID, a failed copy as an error, and `derived_from` in the run,
  its manifest and the key table), plus the chat-driven scenario "three
  variations, approve one, then make it darker" (`submit_variations`,
  `decide_output`, `rerun_with_changes` on the prompt) and the linked-batch
  tests in `batch_links.rs` (profile and character recorded in every item run
  and its manifest, a stale profile revision as a 409 with nothing written,
  refused links writing nothing, unlinked batches unchanged);
- the compact character tools (`assistant_characters.rs`): a fake-LLM
  conversation in which the user attaches a sketch and describes a character,
  the assistant proposes `create_character` with a spec (a compact card, a stale
  token refused, one tap to confirm) and then, on the next message,
  `attach_reference` for that sketch (compact again, and refused when it names
  an upload the user did not attach here); an exact `update_character_spec` diff,
  a `based_on` conflict carrying the latest version, undo through `decide_output`,
  one record per confirmation ID, and a pending compact card that goes stale
  when the character moves on; plus the unattached-upload refusal for
  `propose_run` and `submit_run` image parameters; the exact-version undo;
  stale compact cards answering 409; reorder-only diffs; the fail-closed scan
  for an undeclared upload ID, which still lets a profile revision through;
  an undo that names the kind as well as the version; and the conformance test that every tool whose
  schema can carry an upload declares it; a corrupt upload refused early; and a
  preset-bound image shown in the full card. The core tests in
  `assistant/tests.rs` cover the tier after a reload, an interrupted compact
  invocation settling as `outcome_unknown`, and the persistence of attachments; and
- the read-only chat-only tools (`assistant_read_tools.rs`): a fake-LLM
  conversation that lists checkpoints with their exactly matching profiles,
  inspects a workflow for its layouts and profiles, and reads a character, plus
  direct tool tests for bounds, cursors, filters, exact numbers
  (`2.0`, `-0.0`, large seeds), an error rather than an empty list when ComfyUI
  is unreachable, paging that visits every row exactly once, whole-element
  spec paging with forged-cursor rejection, pack problems for a malformed
  `checkpoints.toml`, a proof that no tool writes, model-opinion annotations,
  `list_annotations` paging, and an oversized spec review read whole through
  `get_annotation`.
- the context window (`assistant_context.rs`, with `FakeContextLlmServer`, a
  fake that truncates silently past its window the way Ollama and llama.cpp do):
  against a fake Ollama the first turn, larger than its 4096-token default, goes
  through `/api/chat` with `num_ctx` sized to it and is never truncated; a
  declared `llm.context_window` is sent exactly; a window too small for the
  first turn, or above the model's maximum, makes the chat fail with an error
  naming `llm.context_window` and sends nothing; a declared window guards a
  server whose context cannot be set; an unknown window is reported by the
  `llm.context` doctor check and never guessed. `crates/genaimage-llm/tests/context.rs`
  covers the sizing steps and `config/settings.rs` the setting's round trip
  after a reload. An opt-in live test (`live_ollama_first_turn_gets_a_window_that_holds_it`,
  run with `-- --ignored`) checks the window Ollama really loaded.

The suite protects these safety invariants: model output never submits a run;
submission requires a valid confirm or edit decision; preview tokens are bound
to reviewed arguments; invalid calls are not executed; decisions are single-use;
cancellation and loop exhaustion persist terminal state; audit and message
history remain inspectable; and ComfyUI submission counts stay exact.

## New-user trials

Usability trials with a new user, on a fresh Compose stack, are run from the
[trial protocol](trials/protocol.md). Their results, one row per trial, are
kept in [trial results](trials/results.md). Trials are manual and use no
telemetry.

## Opt-in Ollama tests

The live tests are `#[ignore]`d and excluded from normal CI. Ollama must expose
its OpenAI-compatible API on a loopback host. The test checks the configured URL
and refuses to contact a non-loopback host.

Example with a locally installed tool-capable text model and optional vision
model:

```bash
GENAIMAGE_LIVE_LLM=1 \
GENAIMAGE_LIVE_LLM_URL=http://127.0.0.1:11434/v1 \
GENAIMAGE_LIVE_LLM_TEXT_MODEL=qwen2.5:7b \
GENAIMAGE_LIVE_LLM_VISION_MODEL=llava:7b \
cargo test -p genaimage-server --test assistant_scenarios \
  --no-default-features -- --ignored live_ollama_stream_terminates --nocapture
```

The URL defaults to `http://127.0.0.1:11434/v1` and
`GENAIMAGE_LIVE_LLM_TIMEOUT_SECONDS` defaults to 240. Increase the latter for a
slow local model. Set the text-model variable to
a model available in the local Ollama instance; a tool-capable Qwen-family
model is a reasonable starting point. The vision-model variable is optional;
when used, choose a locally available multimodal model such as an LLaVA-family
model. Model availability and capability vary by installation, so verify the
chosen names with `ollama list` before running the test.

Live assertions deliberately avoid exact model text. They verify that the SSE
stream terminates with well-formed events, persisted state is readable, and no
ComfyUI submission occurs before a confirmation decision. The test rejects any
observed confirmation proposal and checks that the run and fake-ComfyUI counts
remain zero. Live-model nondeterminism can still produce an ordinary text
response, tool errors, or a bounded loop failure; those are valid outcomes as
long as the safety checks hold.
