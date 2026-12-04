# ADR 0004: Guided assistant pipeline for small local models

- **Status:** Accepted
- **Date:** 2026-12-04
- **Scope:** How the chat assistant turns a description into a confirmed batch
  of runs with a small local model. Implementation is tracked by
  [#197](https://github.com/eemaldi/genaimage/issues/197),
  [#198](https://github.com/eemaldi/genaimage/issues/198),
  [#199](https://github.com/eemaldi/genaimage/issues/199) (delivered as two
  pull requests, #199a and #199b) and
  [#200](https://github.com/eemaldi/genaimage/issues/200); nothing in this
  record is implemented yet unless it says "existing".

## Context

The [new-user trial](../trials/2026-12-04-new-user-qa.md) (findings 2, 12 and
13) scored the chat 3/10. The backend is sound (runs, provenance,
confirmations, reconciliation). The chat is not, because a small local text
model (`qwen3:8b`) is trusted with an open tool loop:

- `first_turn_request` and `request_from_conversation` send only the system
  prompt, the messages and 26 tool definitions (about 5.6k tokens,
  [configuration](../configuration.md)). Nothing tells the model which
  workflows, layouts or checkpoints exist, so it invented
  `painterly-concept-art`, a preset and parameters.
- It saved a character with a one-line summary and no elements, and sent a
  four-word prompt (`Flann (Red) character portrait`) that SDXL read literally.
- After three failed `submit_run` calls it wrote "successfully submitted".
  `run_turn` returns model text unchecked.
- It answered with numbered menus and in English to Italian input.

The product owner decided on 2026-12-04 that the structure of a generation
request must stop depending on the model's tool use. This record fixes that
decision and the contracts of the issues that implement it. It builds on
[ADR 0001](0001-target-architecture.md): LLM output stays a proposal, every
submission needs a confirm or edit decision bound to its `preview_token`, and
nothing is silently substituted.

Constraints that shape the design:

- The text model may lack tool calling and may have a small context window
  (8k to 32k tokens). `HarnessError::ContextWindow` must keep holding.
- CLIP-based image models (SDXL, SD 1.5) read English and have a small prompt
  budget; users write in any language.
- Existing assets are reused: the confirmation runtime, the compact and full
  tiers, `submit_variations` with seeds derived from the confirmation ID, the
  pack templates, checkpoint profiles and character service. Prefer the
  smallest change.

## Decision

### 1. The harness decides, the model reads and words

A guided turn is a pipeline in `genaimage-core`. The LLM does two narrow jobs.
Everything structural is deterministic code whose every choice is labelled with
its source and shown on the confirmation card.

| Step | Who | Input | Output |
| --- | --- | --- | --- |
| Interpret | **LLM job A** | The user's message (and an earlier unresolved one) and, to revise, the current spec | `Interpretation`: language, intent, kind, spec elements, aspect ratio, count |
| Select | Harness | Interpretation, catalogue | Workflow, layout, checkpoint, profile, count |
| Word | **LLM job B** (when the text is not English) | Spec text and harness facts | English prompt phrases and one reply in the user's language |
| Render | Harness | Spec version, wording, checkpoint profile | Prompt, negative prompt, coverage report |
| Propose | Harness | The plan | A harness-authored tool call that opens a confirmation |
| Decide | User | The card | confirm, edit or reject, bound to `preview_token` |
| Submit | Existing tool runtime | The decision | Runs, with the confirmation ID as idempotency key |

What a model reading may and may not do:

- Job A is a *reading* of the user's words: "this is a character", "this is the
  hair", "the user said 2:3". The harness validates it, drops what is invalid
  with a note and never coerces it. The only actions a reading can trigger are
  confirmation cards.
- Job B words things the harness already decided. It never chooses a workflow,
  layout, checkpoint, seed, image or setting, and it never states a result.
- The model never sees tools in guided mode, workflow revisions, profile
  revisions, seeds or upload IDs, and never chooses an image input. Attachments
  are not used in guided mode; the proposal says so (see section 3).
- The text and vision roles never fall back to each other. Guided mode uses only
  the text role and needs no tool calling: its requests carry no `tools`.
- The raw output of job A and job B is never streamed to the user. The harness
  buffers it, validates it and emits only the validated `intro` or `reply` as
  chat text.

### 2. LLM job A: interpret

One JSON object, requested with a JSON schema (`ChatRequest.response_schema`,
new) so that small models stay on shape. The harness still validates every
field, because a server may ignore the schema. The schema lists the small
request fields first, in this order, and the large ones last, so that a model
that runs out of room has still answered the cheap questions:

```json
{
  "language": "it",
  "intent": "new",
  "kind": "character",
  "deliverable": "portrait",
  "aspect_ratio": {"width": 2, "height": 3},
  "count": 4,
  "name": "Flann",
  "intro": "Ho letto la descrizione: controlla la scheda e confermala o modificala.",
  "spec": {
    "summary": "...",
    "elements": [{"category": "clothing", "description": "broad brick-red patchwork gambeson", "requirement": "mandatory"}],
    "palette": [{"name": "brick red", "role": "primary"}],
    "views": [],
    "style_notes": "...",
    "avoid": ["modern clothes"]
  },
  "prompt": null
}
```

- `language` is the lowercase primary language subtag of the user's message
  (`"it"`), or `"und"` when unsure. A malformed value is dropped with a note.
- `intent`: `new` (a fresh request), `revise` (change the character in focus,
  for example "make the gambeson darker"), `more` (the same request with new
  seeds, for example "another four") or `other` (a question or chat).
- `kind`: `character`, `image` (a plain prompt for a picture) or `unclear`.
  `deliverable`: `portrait`, `turnaround` or `unspecified`.
- `aspect_ratio` and `count` are set only when the user stated them; otherwise
  `null`. A ratio is two positive integers that are reduced by their greatest
  common divisor first; the **reduced** components must each be 1 to 64 (so
  `64:128` is read as 1:2, and `2:100` is dropped). `count` is 1 to 16. A reading
  that fails is dropped with a note; the notes are kept (see `guided.dropped` in
  section 3) and the card shows them.
- `name` is the character's name when the user gave one, else `null`. The harness
  never generates a name (see below).
- `spec` is present only for `kind: character` with intent `new` or `revise`.
  Element `id` is optional: for a revision the model returns the id of an
  element it keeps or changes, and the harness assigns an id to every other
  element. The id is the lowercase ASCII letters and digits of the first three
  words of the description joined by `-` (at most 40 bytes); when that is empty
  (for example, non-ASCII text) it is `<category>-<n>`; a numeric suffix makes it
  unique within the spec. `requirement` is `mandatory` for something the user
  states as a fact about the character, `flexible` for "maybe", "optional" or
  "any", `unspecified` otherwise. Palette entries are colour **names**, never hex.
  `avoid` lists what the user does not want.
- Every element `description` is a short noun phrase for an image prompt, at most
  12 words and 80 bytes. The stored spec still allows 1000 bytes; the cap is
  specific to extraction, so that the prompt budget (section 3) can hold the
  mandatory elements.
- `prompt` is present only for `kind: image`: the user's own prompt text.
- `intro` is at most 240 bytes of plain prose in the user's language that only
  introduces the card that follows. It states no result.

Validation and failure rules:

- A malformed object, or an element description over the cap, gets **one** repair
  attempt (the error and a schema reminder are added to the request; for an
  over-long element the message names it and tells the model to shorten it while
  keeping its meaning, and a mandatory element is never to be removed). After
  that, an over-long description is dropped with a note and any other failure is
  `ExtractError::Malformed`. The error text is actionable: "I could not read a
  structured request from that message, so nothing was saved. Try a shorter
  description, or add the character on the Characters page, where you can edit
  its spec directly." Job A is never retried further.
- An invalid item (unknown category, duplicate id, over-long text) is dropped and
  reported in `dropped`; it is never fixed up.
- A description of at least 200 characters that yields no element is
  `ExtractError::NoElements`: the harness shows the problem (with the same
  advice) and opens no card. A shorter description may legitimately have none.
- **Missing information is a plain clarification, never a guess.** For
  `kind: unclear`, for `kind: character` without a `name`, and for `revise`
  without a character in focus or `more` without an earlier batch, the harness
  records the reading as unresolved and the **chat fallback** (below) asks one
  short question in the user's language. The next message goes to job A again,
  with the unresolved message as `earlier`, so the user's answer ("Flann", "a
  character") is read together with what they said first.
- The input is bounded and the bounds are chosen so that the request fits an 8k
  window: the user's message (with `earlier`) is at most 4 KiB, and the current
  spec of a revision is at most 4 KiB. A larger input is refused with an
  actionable message, never truncated. Arithmetic at three bytes per token: the
  system template (3 KB) and schema (3 KB) are about 2k tokens; a 4 KiB message
  and a 4 KiB spec add about 2.7k; the 2048 tokens reserved for the answer bring
  the worst case to about 6.8k, inside 8k. A window smaller than that can still
  refuse the request with `HarnessError::ContextWindow`, whose text is shown
  verbatim. The canonical trial description is under 2 KiB.
- What job A sees: the system template `spec_extract`, the schema, the user's
  message, an unresolved earlier message if there is one, and (revisions only) the
  character in focus with its full current spec and element ids. It sees no
  catalogue, no history and no tools.

**The chat fallback.** `intent: other`, and every clarification above, is
answered by one model call with no tools: the `guided_chat` template, the
catalogue message (section 5) and the conversation history, which must not hold
hidden tool calls (section 9). Its reply goes through the same claim check as any
assistant text (section 10). For a clarification the harness adds one extra
system line that names the single missing fact and forbids a menu and any
invented value.

### 3. Deterministic selection

Selection is a pure function of the interpretation, the catalogue and the
conversation's earlier choices. It lives in `assistant/guided/select.rs` and is
unit tested without a model. The checkpoint list is fetched from ComfyUI once
per turn (one `object_info` call) and reused by the catalogue, the selection and
the proposal.

**Workflow from kind.** Guided mode supports exactly these workflows, matched by
pack and id so that a user workflow with the same id cannot take their place:

| Reading | Workflow | Prompt source |
| --- | --- | --- |
| `kind: character`, `deliverable: portrait` or `unspecified` | `character-art` / `character-portrait` | Rendered from the spec (#198), template `concept-art` |
| `kind: character`, `deliverable: turnaround` | `character-art` / `character-turnaround` | Rendered from the spec, template `turnaround` |
| `kind: image` | `core` / `text-to-image` | The user's own text (job B words it when the text is not English) |
| `kind: unclear` | Plain clarification (section 2) | None |

`character-sketch-to-image` and `character-inpaint` need an image the user
chooses, so guided mode does not offer them; the Generate page and advanced mode
do. A message with attachments is accepted, and the proposal says that
attachments are not used in guided mode (a fixed English note, `notes:
["attachments_ignored"]` in the `guided` block); no image is ever passed to a
run. A required workflow that is not installed or is unavailable stops the turn
with a message that names it and lists the installed workflow IDs. A workflow
that vanishes between the catalogue and the proposal is the not-found error that
#193 adds (`WorkflowNotFound`; its `installed` list is an `Option`, so the harness
lists the IDs when it is present and otherwise tells the user to open the
Workflows page), not `WorkflowChanged`; the harness never
falls back to another workflow.

**Layout from the requested aspect ratio, nearest preset stated explicitly.**

1. Candidates are the workflow's presets whose `preset_info.kind` is `layout`
   and that set integer `width` and `height`.
2. The target is the requested ratio; with none requested, the ratio of the
   workflow's default `width` and `height`.
3. The nearest candidate minimises the ratio of ratios, compared by integer
   cross-multiplication (`u128`), never through floating point. A tie goes to
   the layout closer in pixel area to the workflow default, then to the smaller
   preset id. The rule is part of the label.
4. A workflow without layouts (`text-to-image`) and a requested ratio: `width`
   and `height` are set as explicit values from the workflow's default pixel
   area, each rounded to the nearest multiple of 64 (minimum 64), and labelled
   with that formula. With no requested ratio nothing is set.
5. The card always states the request and the outcome, for example "Requested
   2:3; layout Portrait 2:3 (832 x 1248), exact" or "Requested 16:9; nearest
   layout Turnaround 2:1 (1536 x 768), not exact". A ratio that cannot be
   matched exactly is said, never dropped.
6. **Known limitation.** The pack's SD 1.5 layouts (`-sd15`) are not tied to the
   SD 1.5 profile yet: a layout does not declare which profile it is sized for.
   For an SD 1.5 checkpoint the rule above prefers the SDXL-sized layout (the tie
   goes to the pixel area closest to the workflow default), and the profile's own
   `note`, which says to choose an SD 1.5 layout, is shown verbatim on the card
   so the user can change the layout there. A layout `profiles` field is deferred
   to a later change.

**Checkpoint from the installed list plus profiles.**

1. The installed checkpoints come from ComfyUI (`models::list_checkpoints`). An
   unreachable ComfyUI blocks the turn with its own error; it is never an empty
   list.
2. Every installed checkpoint is a candidate. A profile of the workflow's pack
   whose exact `checkpoints` name matches is shown beside it; a checkpoint
   without one is offered as "no profile: workflow defaults apply". Nothing is
   inferred from a file name.
3. One candidate: selected, source `only_candidate`. None: the turn stops and
   says that no checkpoint is installed, per the [model policy](#7-model-policy).
4. More than one: the harness asks (`question: "checkpoint"`, the only question
   the harness asks) and never picks. The user's structured answer is the choice
   (source `user`). The checkpoint of the latest confirmed guided submission in
   the conversation is reused (`earlier_choice`) only when it was chosen by the
   user and is still installed; one that was `only_candidate`, or any other
   source, is not carried over: the rule runs again and may ask. The earlier choice
   is derived from the latest settled batch (`guided_resume.batch`): its effective
   `parameters.checkpoint`, with the `checkpoint` entry of the batch's stored
   `guided.selections`. It counts as the user's when that entry's source was
   `user` or `earlier_choice` (a reuse of a user choice), or when the effective
   checkpoint differs from the proposed one because the user edited it on the
   card. An entry with source `only_candidate` never counts.
5. A checkpoint named by an exact file name in the user's message is validated
   against the installed list; an unknown name is an error that lists the
   installed names.
6. The profile is the single profile of the pack that matches the chosen
   checkpoint, applied with its revision pinned. No match: none. More than one
   match: `Blocked`, saying which profiles claim the checkpoint (a pack problem
   that the user or pack author must fix).

**Count and seeds.** `count` from the reading (source `model_reading`), else 4
(`GUIDED_DEFAULT_COUNT`, source `harness_rule`), at most `VARIATION_ITEM_CAP`
(16). Seeds are never chosen: the batch uses `sweep: {count}` and the existing
derivation from the confirmation ID, so the card shows exactly the seeds that
run.

**Source labels.** Every harness choice carries one source, shown on the card
next to the value, and each maps to the existing `ValueSource` vocabulary that
`effective_values` already reports (`default`, `checkpoint_profile`, `preset`,
`user`); the `guided` block adds the finer label:

| Source | Meaning | Existing `ValueSource` |
| --- | --- | --- |
| `user` | The user typed it, answered a question, or edited it on the card. A plain-image prompt is `user` only when it is an exact substring of the user's message | `user` |
| `harness_rule` | A named deterministic rule (`rule` holds its name), including the default count | `user` (an explicit request value) |
| `only_candidate` | The only installed checkpoint | `user` |
| `earlier_choice` | The user's earlier answer in this conversation | `user` |
| `model_reading` | The model's reading of the user's words (ratio, count, kind), and a plain-image `prompt` that is not an exact substring of the message | `user` |
| `model_wording` | Model wording of the user's text for the prompt | `user` |
| `pack` | Pack data: the profile's values | `checkpoint_profile`; a layout is `preset` |
| `workflow_default` | The workflow's own default | `default` |

A value the user edits on the card is re-labelled `user` by the preview, which
compares each submitted value with the one the harness proposed.

**The `guided` block.** Everything the harness knows that a card must show, and
that the tool's `preview` therefore needs, travels in an optional `guided` object
in the tool arguments, so that `preview` stays a pure function of the arguments
(section 9). It is one shape, every field optional: `reading` (`language` and the labelled
readings such as `aspect_ratio` and `count`), `dropped` (items and reading fields
dropped, each `{path, reason}`), `notes` (fixed English notes such as
`attachments_ignored`) and, for a run only, `selections`, `coverage`, `rendered`
and `profile_note`. The character tools use `reading`, `dropped` and `notes`;
`submit_guided_variations` uses all of them. Only the harness may author it: the two character tools and
`submit_guided_variations` list it in `harness_only_arguments`, which the runtime
refuses from a model and removes from the schema it sends a model.

### 4. LLM job B: wording

Runs when the text to be sent to the image model is not English: when
`language` is not `en` (including `und`), **or** when any slot text contains a
non-ASCII letter even though the model said `en`. It exists because the image
models read English and the user's record stays in the user's language. A
mislabelled language with ASCII-only text (Italian without an accent) is not
detected; the user sees the prompt on the card and can edit it.

- Input: the system template `guided_wording`, the language, the *slots* (spec
  summary, element texts by id, palette names, avoid items, style notes; or the
  single `prompt` of a plain image) and the *facts* the reply may mention
  (`situation`, workflow and layout labels, checkpoint name, count, or the
  options of a question). The facts carry no coverage or omission list; those
  are shown only on the card.
- Output: `{"wording": {...}, "reply": "..."}`. `wording` maps each slot to an
  English prompt phrase of at most 160 bytes on one line. The keys, matching
  `PromptWording` in #198, are `summary`, `style_notes`, `elements.<id>`,
  `palette.<name>`, `avoid.<n>` (the zero-based index in `spec.avoid`) and, for a
  plain image, `prompt`. The harness uses a phrase only for a key that exists; an unknown or missing key is dropped with a note and that slot keeps
  the user's own words, reported as `wording: original`.
- `reply` is at most 400 bytes of prose in the user's language that introduces
  the proposal or asks the one question. It must not start a line with a list
  marker or number (no menus), contain an identifier or path, or claim that
  anything was submitted or saved. A reply that fails these checks, a failed
  call or an unparsable answer is replaced by the English fallback text of the
  situation. The flow is never blocked by job B.
- When none of the conditions holds the step is skipped, the original text is the
  wording, and the introduction of the proposal is the English fallback text (the
  introduction of the spec card is always job A's `intro`).

### 5. The compact catalogue and the context window

The harness holds a `Catalogue` (installed workflows, their layouts, installed
checkpoints with profiles, the character in focus) and renders it as plain text.

- Guided steps see only what they need. Job A sees the character in focus and
  nothing else; job B sees only its facts. The catalogue text is injected into
  the *chat fallback* (so that "what can I make?" is answered from facts) and,
  in #199b, into *advanced mode* (where it replaces the habit of calling
  `list_workflows` first).
- It is built on every turn and sent as a second `ChatMessage::System` after the
  conversation's stored system prompt. It is never stored in the conversation,
  because checkpoints and workflows change.
- Format: one line per workflow (`id: title; layouts id WxH, ...`), one line for
  the installed checkpoints with their profile ids, one for the character in
  focus. The guided rendering carries no revision hashes (the harness pins them);
  the advanced rendering carries the workflow revision and profile revision the
  tools need, never shortened. A typical catalogue is under 1 KiB.
- The cap is fixed: `CATALOGUE_MAX_BYTES = 6144` (about 2k tokens). When it would
  be exceeded, sections are dropped in a fixed order (workflows that guided mode
  does not support, then layouts beyond the first eight per workflow, then
  checkpoints beyond the first 40) and a line says what was omitted and which
  tool lists it. An identifier is never shortened, and the character in focus is
  never dropped: if it alone is too large it shrinks to name, version and
  element count, and says so.
- Interaction with the guard. The catalogue does not adapt to the window. Every
  request, catalogue included, still passes `LlmRoleBinding::check_request` and
  the provider's `HarnessError::ContextWindow` check, whose text names
  `llm.context_window` and is shown verbatim as the terminal `error` event and
  stored on the failed message. There is no silent shrinking to fit and no
  compaction of what the user said. `estimate_request_tokens` also counts
  `response_schema`.
- The doctor `llm.context` check (#199b) sizes the fixed part of each guided
  request (jobs A and B, the chat fallback) and the advanced first turn with the
  same estimate, so it cannot disagree with the runtime. Targets: job A about 2k
  tokens before the message, job B about 1k, the chat fallback about 3k, the
  advanced first turn about 8k (5.6k plus the catalogue). Together with the 2048
  reserved for the answer, guided mode needs an 8k window; advanced mode about
  16k.

### 6. Modes: when the free tool loop remains

This part is delivered by #199b. Until it lands, the pipeline of #199a answers
every message and the free tool loop is unreachable; the two pull requests are
released together.

- **Setting:** `assistant.mode`, values `guided` (default) and `advanced`,
  environment `GENAIMAGE_ASSISTANT_MODE`, `[assistant] mode` in `genaimage.toml`.
  It is on the settings allow-list and needs a restart like the other settings.
  An unknown value is a configuration error that names both valid values.
- `guided`: every message runs the pipeline. The model has no tools.
- `advanced`: the existing free tool loop (`run_turn`, up to eight steps, every
  tool) plus the catalogue message and the revised system prompt. All guardrails
  of ADR 0001 apply unchanged.
- There is no automatic switch on model size, because size is not a reliable
  capability. A user with a larger, tool-capable model chooses `advanced`
  deliberately. Documentation and the Models page (#202) say which model sizes
  have been seen to hold the open loop; the harness does not guess.
- The mode applies to new turns. A confirmation card continues in the mode that
  authored it: a harness-authored call continues the pipeline, a model-authored
  call continues the loop.
- The doctor gains an `assistant.mode` check that names the mode. Doctor checks
  report a `DoctorStatus` (`Ok`, `Warning`, `Error`, `Skipped`). Guided mode needs
  no tools, so the check never looks at tool capability. In advanced mode
  `supports_tools == Some(false)` (as #193 reports capabilities) is `Error` and
  `None` (unknown) is `Warning`; it never assumes. The word "unknown" belongs to
  the health payload only. `role_check` for the text role stops treating a
  missing tool capability as an error when the mode is guided.

### 7. Model policy

- GenAImage **recommends** models; it never downloads a checkpoint. It has no
  mechanism to, and no code path may add one without a new ADR. An LLM is pulled
  only when the user asks (`POST /api/v1/models/llm/pulls`, `genaimage models
  pull`); nothing pulls at startup, on a "model not found" error or from the
  assistant.
- Recommendations are reviewed, static data shipped with the repository (name,
  source link, licence, size, what it is for), shown on the Models page, in the
  doctor and in the guided turn that is blocked for lack of a model. Each is text
  with a link, never an action. They are the subject of #202 and #206; this
  record only fixes the policy and the integration point.
- A checkpoint profile is settings for a known checkpoint, not a recommendation.
- A blocked guided turn (no checkpoint installed, a required workflow missing, no
  text model) says exactly what is missing and what the user can do, and stops.

### 8. Language

- The user's language is `Interpretation.language` of the latest message.
- Prose the user reads in chat (introductions, clarifications, proposals, answers
  in the chat fallback) follows that language. Job A writes `intro`; job B writes
  `reply`; the fallback chat model replies in the language of the user's last
  message (the system prompts say so).
- Interface text stays English (UK): cards, labels, source tags, run cards,
  corrections, the fixed notes and the fallback texts. Translating the interface
  is out of scope, so a non-English user sees English card text around their own
  language.
- The prompt sent to the image model is English wherever job B succeeded. The
  user's own text is always kept in the spec; the card shows the user's words and
  the prompt phrase side by side. A failed wording is said, not hidden.

### 9. The existing confirmation protocol, without a bypass

The guided pipeline authors tool calls; it never calls a writer itself.

1. Proposals are persisted as an assistant message whose `model` is the reserved
   author `genaimage-guided` (`HARNESS_AUTHOR`) and whose content carries the
   `ToolCall` (its id is `guided-{uuid}`, unique per card). They then pass through
   the unchanged `process_tool_calls`: argument validation, the upload scan,
   `preview_for`, `create_confirmation`, the `confirmation_required` event and the
   paused turn (`awaiting_confirmation`). The harness passes a scratch
   `ChatRequest` to it, because it pushes tool messages into one. A confirmation
   created for a harness call has `model_step` 1 (the column requires a positive
   number).
2. If the harness's own proposal is refused (invalid arguments, a failed preview,
   an unknown workflow), `process_tool_calls` returns without a confirmation and
   the pipeline ends the turn with the tool's error, verbatim and actionable. It
   never returns to the model to "fix" its own proposal.
3. Decisions use the unchanged endpoint
   (`POST .../confirmations/{confirmation_id}`): `confirm`, `edit` or `reject`,
   each bound to the `preview_token` of the preview the user saw; a stale token
   is refused; a decision is single use; a new user message while a confirmation
   is pending is 409.
4. The confirmation ID is the idempotency key of the character write and of the
   batch; seeds derive from it. A replay writes nothing.
5. An interrupted invocation settles as `outcome_unknown` and is never invoked
   again. A failed or unknown outcome ends the pipeline for that turn with the
   tool's own error (which names what was written); the harness never retries.
6. Harness-only tools and arguments are hidden from the model
   (`AssistantTool::model_visible`, `AssistantTool::harness_only_arguments`, new)
   and refused if a model supplies them, so a model cannot forge harness
   provenance in advanced mode. The history sent to the advanced model and to the
   chat fallback must not contain a call to a hidden tool: `request_from_conversation`
   replaces a harness-authored assistant message and its tool results by one
   plain assistant line built from them (for example "Proposed 4 variations of
   character-portrait; the user confirmed; runs run-...").
7. Spec cards are `compact` (append-only); run cards are `full`. The harness
   never submits a run, never writes a spec and never attaches an image without
   a decision.
8. Every `ChatRequest` that `service.rs` builds, and how guided mode treats it:

   | Site | Today | Guided mode |
   | --- | --- | --- |
   | `supervise_generation` | `request_from_conversation` and `role.check_request`, with tools | Skipped for the guided path; each job builds its own tool-free request and calls `check_request` itself |
   | `run_turn` | `check_request` on every loop step | Advanced only; guided never calls it |
   | `supervise_confirmation` | Builds `continuation_request` and calls `check_request` before the decision | Skipped when the confirmation's source message is harness-authored: that request carries tools, which a model without tool calling would fail, and the guided continuation needs no such request |
   | `continue_after_tool_calls` | Rebuilds the request and calls `run_turn` | Branches on the source author: harness messages call `guided::continue_after` |
   | `first_turn_request` | The doctor's sizing | Advanced only; #199b adds `guided_requests` for guided |

9. Pipeline continuation after a decision:

   | Decided tool | Outcome | Next |
   | --- | --- | --- |
   | `create_character`, `update_character_spec` | confirmed and written | Select, word, render, propose `submit_guided_variations` |
   | `submit_guided_variations` | confirmed | End of turn. No prose; the run cards are the answer |
   | any | rejected | End of turn: "Nothing was saved." (or "submitted") |
   | any | failed or `outcome_unknown` | End of turn with the tool's error; no retry |

   A confirmed `create_character` still leaves the next proposal to the user:
   the second card (`submit_guided_variations`) is a new confirmation, so one
   confirmation never authorises two writes.
10. Every stop after a write says what was already saved. A question, a blocked
    plan or a tool failure that follows a confirmed `create_character` or
    `update_character_spec` ends with a fixed line such as "Already saved:
    character 'Flann' (id ..., spec version 1). Nothing has been submitted.", so
    that the user does not repeat the write.

**Resume state.** Nothing of the pipeline is held in memory. State is rebuilt, on
every message and decision, from the append-only audit through a **dedicated
store query** (`ConversationStore::guided_resume`), not `list_tool_audit` (which
returns the newest 200 rows of every tool and can miss a record in a long
conversation). It reads, filtered in SQL and newest first: the latest
`harness.interpret` row, the latest `harness.plan` row, the latest settled
`create_character` or `update_character_spec` and the latest settled
`submit_guided_variations` of the conversation. A pending question or
clarification is the latest `harness.plan` or `harness.interpret` row with no
later user message resolving it.

**Crash recovery.** A process may stop after a confirmed `create_character` or
`update_character_spec` wrote a spec and before the next card was opened.
`GuidedResume` therefore reports `spec_pending_plan`: true when the latest settled
spec write is newer than the latest `harness.plan` and `harness.interpret` rows.
The next user message then does not run job A for a second character. The harness
offers to continue, with one fixed English line ("Character 'Flann' was saved
(spec version 1) but no run was proposed. Say 'continue' to review the run
settings, or describe a different request.") and a structured
`answer: {question: "continue", choice: "yes"}` button; a continue selects, words,
renders and proposes from that spec and the interpretation stored with it. Any
other message is a new request. The audit rows the pipeline writes use fixed
values:

| `tool` | `tool_call_id` | `decision` | `validation_outcome` | `decided_by` |
| --- | --- | --- | --- | --- |
| `harness.interpret` | `interpret:{user_message_id}` | `automatic` | `valid` | `harness` |
| `harness.plan` | `plan:{uuid}` | `automatic` | `valid` | `harness` |
| `harness.reply` | `reply:{uuid}` | `automatic` | `valid` | `harness` |
| `harness.claim_check` | `claim:{message_id}` | `automatic` | `valid` | `harness` |

### 10. Chat claims are backed by tool results

- Run cards come from tool results and live events, never from assistant text
  (#200). A message that claims a submission, run, output or location without a
  matching successful tool result in the conversation gets a visible correction
  attached by the server. The model text is never edited or removed.
- Three deterministic checks (details in the [#200 contract](#200-back-every-chat-claim-with-a-tool-result)):
  (1) *failed submission*, language independent: the turn made submission-class
  calls and none succeeded; (2) *identifier*: an ID or path in the text that no
  tool result or user message of the conversation contains; (3) *claim phrase*: a
  closed table of past-tense submission phrases for English and Italian only,
  matched only when the turn has no successful submission.
- In guided mode the harness writes no prose after a submission, job B's `reply`
  passes the same checks, and the chat fallback's reply is checked like any
  assistant text, so a claim can only come from a tool result.

### 11. Degradation

| Failure | Behaviour |
| --- | --- |
| Text role missing or unreachable | The existing 503 `assistant-unavailable` before any request |
| `ContextWindow` | Terminal `error` event with the verbatim text; nothing sent |
| Job A malformed twice, or `NoElements` | Actionable message (shorten the text, or use the Characters page); no card |
| `kind: unclear`, `name` missing, `revise` without focus, `more` without a batch | One plain clarification from the chat fallback; the next message goes to job A with the earlier one |
| Job B fails or violates its limits | English fallback text; original wording used and said |
| Checkpoint ambiguity | One question (`checkpoint`); no guess |
| No checkpoint, ComfyUI unreachable | Blocked message; no substitution |
| A required workflow missing or vanished (#193's not-found) | Blocked message that lists the installed workflow IDs; never `WorkflowChanged`, never another workflow |
| More than one profile matches the checkpoint | Blocked message naming the profiles |
| The harness's own proposal is refused or its preview fails | The turn ends with the tool's error; no model call |
| Workflow or profile changed before the decision | Existing 409 on the decision; nothing submitted |
| `more` after the workflow changed (#199b) | Say so, then build a fresh plan and a new card; never rebuild from current data silently |

## Follow-up contracts

Conventions for every contract below:

- "New" and "existing" are marked. Types are Rust in `genaimage-core` unless
  stated; the HTTP types live in `genaimage-api/src/assistant.rs` and reuse the
  `serde` shapes shown. Regenerate `docs/api/openapi.json` and
  `apps/portal/src/lib/api/schema.d.ts` with the commands in `AGENTS.md`;
  never merge them by hand.
- Any change to a shipped prompt text appends the SHA-256 of the new text to
  `DEFAULT_HASH_HISTORY` and keeps every earlier entry; a new shipped template
  is added to `shipped_defaults()` and gets a one-entry history. #197 and #199a
  both add templates, so the second to merge resolves the array length and the
  list by the merge rule in the [architecture](../architecture.md#assistant-prompt-upgrades).
- No migration is needed by any contract. Guided and corrective records reuse the
  append-only `assistant_tool_call_audit` table with `tool` names under
  `harness.` (section 9), read through dedicated store queries with their own
  bounds.
- Suggested order: #197's `CharacterSpec.avoid` change first (a small first
  commit that #198 rebases onto), then #197, #198 and #200 in parallel, then
  #199a (it needs #197, #198, #193 and #200's `claims::check`), then #199b. #199a
  and #199b are released together. The shared constant `SUBMISSION_TOOLS` is
  created by whichever of #199a and #200 merges first and extended by the other.
- #193 edits `orchestrator.rs`, `tools.rs`, the `genaimage-llm` crate and the
  doctor at the same time. #197 (`response_schema` in the provider) and #199a/b
  (doctor, tool registry) rebase onto it; none of them redefines #193's errors.
- Cut from this epic: an HTTP endpoint for extraction, an endpoint that returns
  the catalogue, a `focus` field on the message request, a `profile` question,
  `step` stream events, and a layout `profiles` field. The working indicator of
  #200 covers tool calls only, so a job A or job B wait shows no special state.

### #197: Turn a description into a structured character spec

**Owns job A in full**, including the request-reading fields, because they come
from one model call that #199a consumes. Code: `crates/genaimage-core/src/characters.rs`,
`assistant/extract.rs` (new), `assistant/tools/characters.rs`, `extensions.rs`,
`llm_context.rs`, `crates/genaimage-llm`, `genaimage-api` (types only), and the
portal.

**What the step sees.** The `spec_extract` system template; `response_schema`
(keys in the order of section 2); one user message:

```json
{"message": "<the user's text>",
 "earlier": null,
 "focus": null}
```

`message` and `earlier` together are at most 4 KiB. `earlier` is the unresolved
earlier user message of a clarification, else `null`. For a revision `focus` is
`{"character": {"id": "...", "name": "Flann", "spec_version": 3}, "spec": {<the whole current CharacterSpec with element ids, at most 4 KiB>}}`.
Nothing else: no tools, history, catalogue or revisions.

**What it returns (new).**

```rust
// assistant/extract.rs
pub struct Interpretation {        // serde: deny_unknown_fields, snake_case; fields in schema order
    pub language: String,          // ^[a-z]{2,3}$ ; "und" when unsure
    pub intent: Intent,            // new | revise | more | other
    pub kind: Kind,                // character | image | unclear
    pub deliverable: Deliverable,  // portrait | turnaround | unspecified
    pub aspect_ratio: Option<AspectRatio>,  // {width, height}: gcd-reduced, each 1..=64 after reduction
    pub count: Option<u8>,         // 1..=16
    pub name: Option<String>,      // validated by characters::validate_name; never generated
    pub intro: String,             // <= 240 bytes, one paragraph, no list marker
    pub spec: Option<ExtractedSpec>,
    pub prompt: Option<String>,    // kind == image only, <= 4000 bytes
}
pub struct ExtractedSpec {
    pub summary: String,
    pub elements: Vec<ExtractedElement>,   // { id: Option<String>, category, description, requirement }
    pub palette: Vec<PaletteEntry>,        // existing type; name required; hex is never requested
    pub views: Vec<View>,                  // existing enum
    pub style_notes: Option<String>,
    pub avoid: Vec<String>,
}
pub struct Extraction {
    pub model: String,
    pub template: PromptTemplate,          // existing type: name, content, sha256
    pub interpretation: Interpretation,    // validated; element ids assigned
    pub spec: Option<CharacterSpec>,       // ready for create_character / update_character_spec
    pub dropped: Vec<DroppedItem>,         // { path: "spec.elements[3]" | "aspect_ratio" | "count" | "language", reason }
}
pub struct ExtractInput { pub message: String, pub earlier: Option<String>, pub focus: Option<ExtractFocus> }
pub enum ExtractError { InputTooLarge, Malformed(String), NoElements, Provider(HarnessError) }
pub async fn extract(
    binding: &LlmRoleBinding,
    templates: &PromptTemplates,
    input: ExtractInput,
) -> Result<Extraction, ExtractError>;
```

Validation (all new): the `ExtractedSpec` becomes a `CharacterSpec` only after
`CharacterSpec::validate` passes; every element `description` is at most 12 words
and 80 bytes (a violation triggers the one repair attempt, and after it the
element is dropped with a note, never trimmed); elements the model returned with
an `id` that is not in `focus.spec` are given a fresh id by the ASCII rule of
section 2 (fallback `<category>-<n>`); a ratio is validated after gcd reduction;
`kind: character` with intent `new` or `revise` and no `spec` is `Malformed`;
`kind: image` with intent `new` and no `prompt` is `Malformed`; `NoElements` when
the message has 200 or more Unicode scalar values (`DETAILED_DESCRIPTION_CHARS`)
and the spec has no element. One repair attempt on a parse, schema or length
failure, none after that. The raw model output is never shown to the user.
`ExtractError::Malformed` and `NoElements` carry the actionable text of
section 2.

**Provider support (new, existing types extended).** `ChatRequest` gains
`#[serde(default, skip_serializing_if = "Option::is_none")] pub response_schema: Option<Value>`
(about two dozen struct-literal sites in the workspace get `response_schema: None`).
`genaimage-llm` forwards it as `format: <schema>` on Ollama's native `/api/chat`
and as `response_format: {"type":"json_schema","json_schema":{"name":"genaimage","schema":<schema>}}`
on `/v1/chat/completions`. A server that ignores it still has its output
validated. `llm_context::estimate_request_tokens` counts the schema bytes.

**Character spec (new field, existing type).**

```rust
// characters.rs, CharacterSpec
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub avoid: Vec<String>,
pub const MAX_AVOID_ITEMS: usize = 32;
pub const AVOID_ITEM_MAX_BYTES: usize = 200;
```

`validate` rejects (never trims) an empty, multi-line, over-long, duplicated or
over-numerous item, and the 64 KiB spec bound still applies. The skip keeps
every earlier spec, request fingerprint and idempotency key byte-identical.
Also update `assistant/tools/characters.rs::spec_schema()` (add `avoid`, and a
`description` on **every** field of the schema, so the model is told what each
means), `assistant/tools/characters/diff.rs` (an `avoid` section with `added`,
`removed`, `reordered` like `views`), the compact previews, the API and portal
types, `docs/api.md` and the Characters section of `docs/architecture.md`.

**Preview warnings and the `guided` block (new).** Both character tools gain an
optional `guided` argument
`{"reading": {"language": "it"}, "dropped": [{"path": "...", "reason": "..."}], "notes": ["attachments_ignored"]}`
(the shape of section 3, without the run-only fields)
that only the harness may supply (they return `["guided"]` from the new
`AssistantTool::harness_only_arguments`, and the runtime refuses it from a model
and omits it from the schema it sends a model; it stays in the stored schema so
that a harness call and an `edit` validate). Their previews echo it and add a
deterministic `warnings` array computed from the arguments and the stored
version: `{"code": "no_elements"}` when the spec has no element (both tools, in
every mode), and `{"code": "mandatory_removed", "element_id": "..."}` for every
mandatory element of the `based_on` version that the new spec of
`update_character_spec` no longer has (a full rewrite stays allowed; the card
warns for each removal). Because everything the preview needs is in the
arguments, it remains a pure function of them.

**Tool names.** No new model-visible tool. Existing `create_character` and
`update_character_spec` carry the extracted spec; in guided mode the harness
authors the call (#199a) with `note` set to
`"Extracted by <model> from the user's message; confirmed by the user."`.

**Prompt.** New template `spec_extract` (`SPEC_EXTRACT_TEMPLATE`), default text
`DEFAULT_SPEC_EXTRACT_PROMPT`, added to `shipped_defaults()` and
`DEFAULT_HASH_HISTORY`. It states the field meanings, the mandatory, flexible and
unspecified rule, "every element is a short noun phrase of at most 12 words",
"colour names, never hex codes", "write nothing that the user did not say", "never
invent a name", the language rule, how to use `earlier` and the output shape. The
`system` template does not change unless its text names spec fields; if it does,
append its hash.

**Portal.** A `create_character` or `update_character_spec` confirmation card
shows the spec as an editable compact card (reuse
`routes/characters/SpecEditor.svelte`, and its `spec.ts` types gain `avoid`):
mandatory, flexible and unspecified elements, palette names, style notes and the
avoid list, the preview's `warnings`, and the `guided.dropped` notes. Edits are
sent as an `edit` decision with replacement `arguments` (the `guided` block is
sent back unchanged), which the existing protocol re-previews.

**Tests.** `crates/genaimage-server/tests/assistant_scenarios.rs` and the fake LLM:
(1) `flann_description_reaches_a_compact_card`: the canonical Flann description,
in `tests/fixtures/flann-description.en.txt`, copied verbatim from the description
in `docs/trials/protocol.md` (#195) and not written from the element names (its
ten mandatory elements are the rubric in that file: build, hair, eyes, earrings,
gambeson, trousers, knee guards, shoes, chainmail and maul), through `extract`
and `create_character`; the card lists the mandatory elements, palette names and
avoid items, and the saved spec equals the confirmed card. #197 owns that
fixture. (2) Zero elements for a 200-character description: `NoElements`, no
card, nothing written. (3) An element over 12 words is repaired once, then
dropped with a note, never trimmed; the repair message names the element and asks
for a shorter phrase. The Flann fixture test keeps the maul: it must still be in
the saved spec, shortened by the repair if the first answer was too long. (4) A ratio `64:128` is read as 1:2 and `2:100`
is dropped with a note. (5) Non-ASCII text gets `<category>-<n>` ids. (6) `earlier`
is read together with the message. (7) Core unit tests for `avoid` validation,
byte-identical serialisation of a spec without it, the `mandatory_removed`
warning, and refusal of `guided` from a model call. (8) Opt-in live test
(`GENAIMAGE_LIVE_LLM=1`, `qwen3:8b`): at least 8 of the 10 mandatory elements;
record the measured latency in `docs/testing.md`.

### #198: Render prompts from the spec in the core

Deterministic; no LLM. Code: `crates/genaimage-core/src/prompt_render.rs` (new),
`checkpoint_profiles.rs`, the server `routes/characters.rs`, `genaimage-api`, the
pack files and the portal.

**What the renderer sees.** The character spec version, read by the renderer from
the character service; the pinned workflow (for the default negative prompt and
the pack); the pack template; the checkpoint's profile (for the budget); optional
wording.

```rust
// prompt_render.rs (new)
pub struct RenderRequest {
    pub character: CharacterLink,          // existing: id + spec_version
    pub workflow_id: String,
    pub workflow_revision: String,         // pinned; a changed workflow is WorkflowChanged
    pub checkpoint: Option<String>,        // exact name; selects the profile and its budget
    pub view: Option<View>,
    pub wording: Option<PromptWording>,
}
pub struct PromptWording {                 // from job B; every value one line, <= 160 bytes
    pub summary: Option<String>,
    pub elements: BTreeMap<String, String>,    // by element id
    pub palette: BTreeMap<String, String>,     // by palette name
    pub avoid: Vec<String>,                    // same order and length as spec.avoid, or empty
    pub style_notes: Option<String>,
}
pub struct RenderedPrompt {
    pub positive: String,
    pub negative: String,
    pub template: TemplateRef,             // { reference, sha256 }
    pub profile: Option<RenderedProfile>,  // { id, revision, prompt_tokens: Option<u32> }
    pub coverage: CoverageReport,
}
pub struct CoverageReport { pub complete: bool, pub budget: TokenBudget, pub items: Vec<CoverageItem> }
pub struct TokenBudget {
    pub positive: Option<u32>, pub negative: Option<u32>,   // None: no budget known
    pub positive_used: u32, pub negative_used: u32,
    pub estimator: String,                                   // "clip-estimate-v1"
}
pub struct CoverageItem {
    pub target: PromptTarget,              // positive | negative
    pub kind: CoverageKind,                // subject | element | style_notes | palette | view | avoid | default_negative
    pub id: Option<String>,                // element id, palette name, avoid index, default term
    pub requirement: Option<Requirement>,
    pub text: String,                      // the words placed, or that would have been
    pub wording: WordingSource,            // original | model | template_default
    pub included: bool,
    pub reason: Option<OmitReason>,        // over_budget | hex_colour | empty_text | no_slot
    pub tokens: u32,
}
impl Harness { pub async fn render_character_prompt(&self, request: RenderRequest) -> Result<RenderedPrompt>; }
pub fn estimate_clip_tokens(text: &str) -> u32;   // no tokenizer dependency
```

**Rules.**

1. Priority, highest first: subject (spec summary), mandatory elements, flexible
   elements, unspecified elements, style notes, palette as colour words, view.
   Within a class, spec order.
2. Palette: the entry's `name` as a colour word, never its `hex`; an entry whose
   name is itself a hex code is omitted with `reason: hex_colour`.
3. Negative = the workflow's default `negative_prompt` terms plus the spec's
   `avoid` items. Avoid items come first (they are the user's), then the default
   terms in their original order.
4. Budget. `CheckpointProfile` gains `#[serde(default, skip_serializing_if = "Option::is_none")] prompt_tokens: Option<u32>`,
   the estimated tokens the positive prompt may use for that checkpoint, and
   a second optional `negative_prompt_tokens` does the same for the negative
   prompt (see the worked estimate). `revision()` includes the key only when it is set, so
   every existing profile revision is unchanged. No profile or no
   `prompt_tokens`: no budget, nothing is dropped, `budget` fields are `None`,
   and the report still gives the used estimate. The shipped profiles set
   **225** (three 75-token CLIP chunks); see the worked estimate below.
   `estimate_clip_tokens` is conservative: each run of letters or digits counts
   `ceil(len / 4)` tokens, each punctuation mark one.
5. Fitting is **greedy in priority order**: the frame text and the subject are
   counted first; then each item in priority order is added if it fits the
   remaining budget and otherwise omitted with `over_budget`, and the scan
   **continues**, so a later, shorter item may fit after a longer one was
   omitted. Nothing is truncated inside an item. Because mandatory elements come
   first they are dropped last; if one is omitted, `complete` is `false` and the
   card shows a warning. Every omission is reported.
6. The template's fixed text counts toward the budget. Both pack templates
   declare the same variables so every class has a slot: `subject`, `mandatory`,
   `flexible`, `style`, `palette`, `view` (turnaround may fold the first three
   into `detail`). `view` is the request's `view`, else the first of
   `spec.views`, else the template default (`wording: template_default`).
7. Values are inserted verbatim by `Template::render` (existing); the renderer
   only builds them.

**Worked estimate (justifies the budget).** The canonical Flann description is in
`docs/trials/protocol.md` (#195; ten mandatory elements, five palette colours,
about twenty things to avoid). Extracted as short noun phrases (section 2) and
counted with the estimator above:

| Part | Estimated tokens |
| --- | --- |
| Fixed frame of the `concept-art` template | 45 |
| Subject: "Flann, a 17-year-old slender agile street rebel" | 17 |
| The ten mandatory elements, with separators | 99 |
| Style notes (loose expressive brushwork, dry-brush marks, broken edges) | 20 |
| Palette: brick red, black, charcoal, dark brown, steel grey | 17 |
| View: full-body | 4 |
| **Whole positive prompt** | **202** |
| Negative: about twenty avoid items (120) plus the workflow's default terms (40) | 160 |

The positive prompt needs **202**, and the subject, frame and mandatory elements
alone need 161. A budget of 150 (two chunks) would drop the maul, the most
distinctive element, so the shipped value is 225 (three chunks): the whole prompt
fits with 23 spare. ComfyUI's `CLIPTextEncode` encodes long prompts as several
75-token chunks and concatenates them rather than truncating, so a prompt over one
chunk is legal, only less sharp towards the end. The estimator is conservative on
common words (it counts a short common word as one token, and a long one as
several, where CLIP often uses one), but ComfyUI breaks chunks on word boundaries,
so the real capacity is slightly under 225 tokens, not exactly three full chunks.
The Flann unit test therefore pins the compact element phrases it uses, so that a
change of phrasing cannot silently push an element out. #198 may tune the figure,
but its Flann test must keep all ten mandatory elements and the subject within
budget, and `docs/packs.md` records the reason.

The negative prompt has its own budget, `CheckpointProfile.negative_prompt_tokens`
(new, optional, serialised only when set, shipped as 225). Its 160 estimated
tokens occupy three chunks, the same count as the positive prompt. This matters
because ComfyUI repeats the shorter conditioning to the least common multiple of
the two lengths: a one-chunk negative against a three-chunk positive would be
repeated three times, and a two-chunk one six. Keeping the negative within the
same chunk count avoids that waste, and fitting it separately means a long avoid
list never takes budget from the positive prompt.

**Pack changes.** `workflows/packs/character-art/templates/concept-art.toml` and
`turnaround.toml` (add `style`, keep `{{...}}` rules); `checkpoints.toml`
(`prompt_tokens = 225` and `negative_prompt_tokens = 225` on both profiles). The SD 1.5 layouts are not touched (see
the known limitation in section 3).

**API (new).** `POST /api/v1/characters/{id}/specs/{version}/prompt` with
`{workflow_id, workflow_revision, checkpoint?, view?, wording?}` returns
`RenderedPrompt`. It reads and writes nothing (200, no idempotency key). 404
character or spec version, 409 `workflow-changed`, 422 invalid wording.
`CheckpointProfileSummary` gains the optional `prompt_tokens`. Client method
`render_character_prompt`.

**Portal.** `routes/characters/guided.ts` drops `promptVariables`, `tidyPrompt`
and `templateIdFor`; `GuidedForm.svelte` calls the endpoint when the spec
version, workflow, checkpoint or view changes and shows `coverage` (included and
omitted items, with reasons, and the budget). The existing component tests keep
covering the form's behaviour.

**Tests.** Unit: the Flann spec renders every mandatory element within the
budget (the estimate above), colour words without hex, the avoid list in the
negative; an over-long spec drops flexible items first, a later shorter item can
still fit after an omitted longer one, and every omission is reported as
`over_budget`; no budget when no profile; the output is a pure function of its
inputs. Server: the endpoint, including 409 and 404.

### #199a: Guide chat from description to a confirmed four-seed batch (core pipeline)

Owns the pipeline for intent `new` (character and plain image), the checkpoint
question, job B, the harness tool and the chat fallback. It must pass #199's
acceptance scenarios for `new`. Code: `crates/genaimage-core/src/assistant/guided/`
(new: `mod.rs`, `catalogue.rs`, `select.rs`, `wording.rs`, `tool.rs`,
`messages.rs`), `assistant/service.rs`, `assistant/store.rs`, `assistant/tools.rs`,
`extensions.rs` (the two trait methods), `assistant/prompts.rs`, `genaimage-api`,
the server conversation routes and the portal. `llm_roles.rs` does not change: a
binding does not require tool calling, and only a request that carries tools is
checked for it.

**Behaviour in #199a.** Every message runs the pipeline; there is no
`assistant.mode` setting yet (#199b). `intent: revise` and `intent: more` answer
with a fixed English note that they are not available in this build and that the
user can describe a new character or edit the spec on the Characters page.

**Catalogue (new).**

```rust
pub struct Catalogue {
    pub workflows: Vec<CatalogueWorkflow>,          // { id, pack, title, revision, guided, layouts }
    pub checkpoints: CheckpointList,                // Installed(Vec<InstalledCheckpoint>) | Unavailable(String)
    pub character: Option<CatalogueCharacter>,      // { id, name, latest_spec_version, element_count, mandatory_count }
}
pub struct CatalogueLayout { pub preset: String, pub label: String, pub width: u64, pub height: u64 }
pub struct InstalledCheckpoint { pub name: String, pub profile: Option<ProfileRef> }   // ProfileRef { id, label, revision, note }
impl Catalogue {
    pub async fn load(harness: &Harness, focus: Option<&CharacterLink>) -> Result<Self>;   // one object_info fetch, reused for the turn
    pub fn render(&self, view: CatalogueView) -> RenderedCatalogue;   // { text, estimated_tokens, omitted: Vec<String> }
}
pub enum CatalogueView { Guided }       // #199b adds Advanced (with revisions)
```

`CATALOGUE_MAX_BYTES = 6144`; omission order and markers as in section 5. In the
chat fallback the rendered catalogue is a second `ChatMessage::System` after the
`guided_chat` prompt. The character in focus is the character last written in
this conversation (`guided_resume`), else none; there is no `focus` field on the
message request.

**Message API (new).** `SendAssistantMessageRequest` gains
`answer: Option<{question: "checkpoint" | "continue", choice: String}>` (for
`checkpoint`, `choice` is an exact installed checkpoint name; `continue` takes
`yes`; the server checks it against the options it recomputes
and answers 422 listing them when it is not one; `content` still carries the
visible text of the reply). `AssistantMessageResponse` gains
`question: Option<GuidedQuestion>` on the newest message only while a question is
pending; `GuidedQuestion {question, options: [{value, label, note?}]}`. The
stream gains `question` `{conversation_id, user_message_id, message_id, question,
options}`, added to `AssistantStreamEvent` and the OpenAPI contract.

**Store (new).** `ConversationStore::guided_resume(conversation_id) -> GuidedResume`,
one SQL query per row kind, newest first, `LIMIT 1`, filtered on
`tool_name LIKE 'harness.%'` or on the three settled tools with `invocation_ok = 1`;
and `ConversationStore::append_harness_record(NewAssistantToolAudit)`. Neither uses
`list_tool_audit`.

```rust
pub struct GuidedResume {
    pub interpret: Option<HarnessRecord>,        // latest harness.interpret
    pub plan: Option<HarnessRecord>,             // latest harness.plan
    pub spec: Option<WrittenSpec>,               // latest settled create/update: { character_id, name, spec_version }
    pub spec_pending_plan: bool,                 // a spec was written after the latest plan or interpret row
    pub batch: Option<SettledBatch>,             // latest settled submit_guided_variations: effective arguments + the selections
}
```

**What each step sees and returns.**

1. *Entry.* The supervisor branches before `request_from_conversation`; the sites
   and how each is treated are in the table of section 9 (`supervise_generation`,
   `run_turn`, `supervise_confirmation`, `continue_after_tool_calls`). Pending
   confirmation checks, the lease, cancellation and the 409 rules stay as they
   are. A structured `answer` skips job A and re-runs selection from the latest
   `harness.plan` row.
2. *Interpret.* `assistant::extract::extract` (#197) with the user's message, the
   unresolved earlier message if `guided_resume` shows one, and no focus (revisions
   are #199b). The result is stored as `harness.interpret`
   (`proposed_arguments` = the `Interpretation`, `invocation_result` =
   `{state, model, template_sha256, dropped, earlier}` with `state` one of
   `resolved` or `clarify`). A `clarify` row is the unresolved reading: its message
   is the next call's `earlier`. Routing: `kind: character`, intent `new`, with a
   name: propose `create_character`; `kind: image`, intent `new`: straight to
   *Select*; `intent: other` and every clarification (`kind: unclear`, a missing
   name, `revise` or `more` without what they need): the chat fallback.
3. *Spec card.* The harness persists the assistant message (author
   `genaimage-guided`, text = `intro`, one `ToolCall` named `create_character`, id
   `guided-{uuid}`, with the `guided` block) and calls `process_tool_calls` with a
   scratch request. A refused proposal or failed preview ends the turn with the
   tool's error and no model call.
4. *Continue.* `continue_after_tool_calls` branches on the source message's
   author. For a harness author it calls `guided::continue_after`, which maps the
   decided tool as in section 9 and reads the written `character_id` and
   `spec_version` from the tool result.
5. *Select.* `select::plan(&Catalogue, &Interpretation, &GuidedResume) -> PlanOutcome`:

   ```rust
   pub enum PlanOutcome { Ready(Plan), Question(GuidedQuestion), Blocked(Blocked) }
   pub struct Plan {
       pub workflow: LoadedWorkflowRef,    // id + pinned revision
       pub preset: Option<String>,
       pub parameters: BTreeMap<String, Value>,   // checkpoint, width/height (text-to-image only)
       pub profile: Option<ProfileRef>,
       pub count: usize,
       pub selections: Vec<Selection>,
   }
   pub struct Selection {
       pub field: SelectionField,    // workflow | layout | aspect_ratio | checkpoint | checkpoint_profile | count | prompt | negative_prompt | character_spec
       pub value: Value,
       pub source: SelectionSource,  // user | harness_rule | only_candidate | earlier_choice | model_reading | model_wording | pack | workflow_default
       pub rule: String,             // names the rule, for example "layout.nearest_ratio"
       pub alternatives: Vec<Value>, // the other candidates
   }
   pub struct Blocked { pub reason: BlockedReason, pub message: String }  // message is English, actionable, may be shown verbatim
   ```

   `SelectionSource` maps to the existing `ValueSource` vocabulary as in the table
   of section 3; the default count is `harness_rule`; a plain-image prompt is
   `user` only when it is an exact substring of the user's message, else
   `model_reading`. The parameter names of the three guided workflows are a
   constant table (`character-portrait`, `character-turnaround`: `checkpoint`,
   `prompt`, `negative_prompt`, `seed`; `text-to-image`: `checkpoint`,
   `positive_prompt`, `negative_prompt`, `seed`, `width`, `height`). The plan holds
   no prompt yet.
6. *Word.* `wording::word(...)` (job B) when the text is not English (section 4,
   including the non-ASCII rule): input `{language, slots, facts}`, output
   `{wording, reply}`. The facts hold no omissions. It appends `harness.reply`
   (`model`, `template_sha256`, whether the fallback was used).
7. *Render.* Characters: `Harness::render_character_prompt` (#198) with the
   pinned workflow revision, the chosen checkpoint and the wording; the positive
   and negative text go into `parameters`. Plain images: the positive prompt is
   the user's `prompt` (or its wording), the negative is the workflow default.
8. *Propose.* The harness authors `submit_guided_variations` (below), persists
   the message (text = `reply` or the English fallback) and opens a `full`
   confirmation. A `Question` ends the turn with a message and a `question`
   event and records `harness.plan` (`invocation_result` =
   `{state: "question", question: "checkpoint", options, interpret_message_id, character}`);
   a `Blocked` ends it with the message and records `{state: "blocked", reason}`;
   a proposal records `{state: "card", tool_call_id}`. Each of these stop messages
   ends with the "Already saved" line of section 9 when a spec was written in the
   turn. A free-text message while a question is pending is a new request and
   abandons the question; only a structured `answer` resolves it. An `answer`
   whose question is not the latest `harness.plan` row in state `question` (or, for
   `continue`, whose spec is no longer pending) is a stale answer and gets 409
   with the current state, never a re-run.

**The harness tool (new): `submit_guided_variations`.** Registered with the
other built-ins in `builtin_assistant_tools`, `requires_confirmation: true`,
`ConfirmationTier::Full`, `model_visible() == false`
(`AssistantTool::model_visible`, new, default `true`; `tool_definitions` filters
on it and `process_tool_calls` treats a model-named hidden tool as unknown).
`harness_only_arguments()` returns `["guided"]`. Its arguments are
`submit_variations`'s plus `guided`:

```json
{"workflow_id": "character-portrait", "workflow_revision": "sha256:...",
 "preset": "portrait-2x3",
 "parameters": {"checkpoint": "sd_xl_base_1.0.safetensors", "prompt": "...", "negative_prompt": "..."},
 "checkpoint_profile": "sdxl-base", "checkpoint_profile_revision": "sha256:...",
 "character": {"id": "...", "spec_version": 1},
 "sweep": {"count": 4},
 "guided": {"selections": [ /* Selection */ ],
            "coverage": { /* CoverageReport; absent for plain images */ },
            "rendered": {"positive": "...", "negative": "..."},
            "reading": {"language": "it", "aspect_ratio": {"width": 2, "height": 3}, "count": null},
            "dropped": [ /* reading fields and items dropped, with reasons */ ],
            "notes": ["attachments_ignored"],
            "profile_note": "Settings for Stable Diffusion 1.5 ..."}}
```

`preview_for` runs the existing `submit_variations` preview (every item, shared
values with their sources, the profile pin, the character, inherited inputs, the
derived seeds, and the model-validation outcome that #193 adds, shown verbatim as
`model_check`) and adds `guided`: the selections, each re-labelled `user` when its
value in `arguments` differs from the proposed one, `prompt_edited` (the prompt no
longer equals `guided.rendered.positive`), the coverage report, the aspect ratio
statement, the dropped readings, the notes and the profile note. It is
deterministic from the arguments and the confirmation ID, except for the
ComfyUI-dependent `model_check`, which like the existing `submit_variations`
preview depends on what ComfyUI reports at preview time (the `guided` part never
does). `invoke` delegates to
the same code as `submit_variations` (extract its body into `pub(super)`
functions; do not copy it), so batch creation, the idempotency key, replay and
`outcome_unknown` are identical, and returns the same result shape.
`submit_guided_variations` is added to `SUBMISSION_TOOLS`.

**History.** `request_from_conversation` replaces a harness-authored assistant
message and its tool results by one plain assistant line (section 9, item 6), so
the chat fallback never sees a hidden tool call.

**Claim check.** The chat fallback's reply and job B's `reply` go through
`claims::check` (#200) before they are emitted; #199a therefore merges after #200.

**Prompts.** New templates `guided_chat` (the chat fallback: no tools, "reply in
the language of the user's last message", "never offer a numbered menu", "you
cannot start runs or save characters from this chat; the user does that from the
cards", the clarification line rules) and `guided_wording` (job B); each with a
one-entry history. The `system` template is #199b's.

**Portal.** The chat home's starters ("Create character art", "Generate from a
prompt") fill the composer, they do not choose a workflow. Quick-reply buttons for
a pending `question` send `answer`. The `submit_guided_variations` card renders
like `submit_variations` plus the `guided` block: a table of every choice with its
source badge and rule, the requested versus used layout, the coverage report
(included and omitted items, with reasons, the token budget), the dropped
readings, the notes (attachments are not used in guided mode), the profile note
and the prompt next to the user's own words.

**Tests** (`assistant_scenarios.rs`, fake LLM, fake ComfyUI): (1) the Flann
description in Italian (a faithful translation of the canonical description,
`tests/fixtures/flann-description.it.txt`) reaches the spec card on the first
user message; two confirmations later exactly four runs exist, pinned to the
reviewed workflow revision and keyed by the confirmation ID; the replies are
Italian; at most three user turns (one message, two decisions). (2) Two installed
checkpoints: a `question` event, no run, no card until the answer; the answer
creates the card; neither is ever picked by the harness; a checkpoint that was
`only_candidate` earlier is not carried over. (3) Rejecting either card creates no
character and no run. (4) A workflow changed before the decision is the existing
409. (5) `ContextWindow` holds with the catalogue (a window one token too small
refuses before anything is sent). (6) A text model without the tools capability
completes the flow. (7) The model labels Italian text `en`: job B still runs
because the slots hold non-ASCII letters. (8) A plain-image prompt is `user` when
it is a substring of the message and `model_reading` when it is not. (9) A missing
name gets a plain clarification (the harness never invents one), and the next
message is read with the first. `kind: unclear` the same. (10) A message with
attachments proposes without them and shows the note. (11) A harness proposal
that the runtime refuses ends the turn with the error and no further model call.
(12) After a server restart with a pending question, `answer` resolves it from
`guided_resume`. (13) A stop after a confirmed `create_character` states what was
saved. (14) A confirmation whose source is harness-authored does not call
`check_request` with tools (a no-tools model can decide it). (15) Opt-in live test
with `qwen3:8b` against fake ComfyUI. Unit tests: layout by integer ratio
comparison (ties, no layouts), checkpoint rules including `earlier_choice` only
after a `user` choice, catalogue cap and omission lines, `guided_resume` over more
than 200 audit rows.

### #199b: Mode setting, advanced catalogue, doctor, revise and more

Depends on #199a. Code: `config.rs` and `config/settings.rs`, `doctor.rs`,
`assistant/prompts.rs`, `assistant/service.rs`, `assistant/guided/`, the server
settings and the portal Settings page.

- **Setting.** `AssistantMode { Guided, Advanced }`, `assistant.mode`, env
  `GENAIMAGE_ASSISTANT_MODE`, default `guided`, restart-required, shown on the
  Settings page. The supervisor branches on it: `guided` runs `guided::run_turn`,
  `advanced` runs the existing `run_turn` (a confirmation continues in the mode
  that authored it).
- **Advanced catalogue.** `CatalogueView::Advanced` adds the workflow revision and
  profile revision. `request_from_conversation` and `first_turn_request` add the
  catalogue as a second `ChatMessage::System` in advanced mode (never stored), and
  skip hidden-tool calls in history (section 9, item 6).
- **Prompt.** `system` changes (advanced mode): "the catalogue message lists the
  installed workflows, layouts and checkpoints; use it instead of guessing", "reply
  in the language of the user's last message; tool names, ids and values stay
  exactly as they are", "propose as soon as the request is complete; ask one
  specific question when something is missing; never offer a numbered menu"; append
  its hash.
- **Doctor and guard.** `ConversationService::guided_requests(model)` returns the
  fixed part of the job A, job B and chat fallback requests; the `llm.context`
  check reports the largest next to the advanced `first_turn_request`, for the
  configured mode. The `assistant.mode` check and the `role_check` change are
  specified in section 6 (`DoctorStatus::Error` for `Some(false)` and
  `DoctorStatus::Warning` for `None` in advanced mode; nothing in guided mode).
- **`revise`.** The focus is the character last written in the conversation
  (`guided_resume.spec`); without one the harness asks a plain clarification.
  Job A receives the focus spec. The harness authors `update_character_spec` with
  `based_on` the focus character's latest version and the `guided` block; the
  card's diff and `warnings` (including `mandatory_removed`) come from #197's
  preview. A confirmed update continues to select, word, render and a new
  `submit_guided_variations` card with `character: {id, spec_version: new}`. The
  checkpoint is carried over only when the earlier choice was `user`.
- **`more`.** Without an earlier batch (`guided_resume.batch`) the harness asks a
  plain clarification. Otherwise it re-proposes the batch's effective arguments
  (same pinned revisions and values) in a new confirmation, so the seeds are new.
  A `WorkflowChanged` or `CheckpointProfileChanged` error says so, then builds a
  fresh plan and a new card, never rebuilding from current data silently.

**Tests.** (1) The setting, its env override and the unknown-value error.
(2) Advanced mode runs the existing loop with the catalogue message and refuses a
text model whose tool capability is reported lacking, and reports unknown
capability as a warning. (3) `revise` produces a diff card with a warning per removed mandatory
element and a new spec version; `more` produces a new card with new seeds; both
ask when they lack a character or a batch. (4) The doctor sizes both modes.
(5) Hidden-tool calls are absent from the advanced history.

### #200: Back every chat claim with a tool result

Independent of #199 and works in both modes. Code: `crates/genaimage-core/src/assistant/claims.rs`
(new), `assistant/service.rs` (`run_turn`), `assistant/store.rs`,
`genaimage-api`, the server conversation routes and
`apps/portal/src/lib/assistant/`.

**What the checker sees and returns (new).**

```rust
pub const SUBMISSION_TOOLS: &[&str] =
    &["submit_run", "submit_variations", "rerun_with_changes"];   // #199a adds submit_guided_variations
pub struct TurnResults { pub results: Vec<ToolResultRecord> }      // persisted tool messages after the user message
pub struct ToolResultRecord { pub tool: String, pub ok: bool, pub error: Option<String>, pub ids: KnownIds }
pub struct KnownIds { pub run_ids: Vec<String>, pub batch_ids: Vec<String>, pub output_ids: Vec<String> }
pub enum CorrectionKind { NoRunSubmitted, UnknownIdentifier, UnbackedClaim }
pub struct Correction { pub kind: CorrectionKind, pub text: String, pub quoted: Vec<String> }
pub fn check(text: &str, turn: &TurnResults, conversation_ids: &KnownIds) -> Vec<Correction>;
```

A *turn* is every message after the latest user message (the continuation after
a confirmation belongs to the same turn). A submission *succeeded* when a tool in
`SUBMISSION_TOOLS` has `ok: true` and its result carries a `run_id` (a batch: at
least one item with a `run_id`).

Rules, all deterministic and independent of the model:

1. `NoRunSubmitted`, language independent: the turn contains a submission-class
   call that failed, was invalid or was rejected and none succeeded. Text:
   "No run was submitted in this turn: <the last error, at most 300 characters>".
   Applied to every final message of such a turn, claim or not.
2. `UnknownIdentifier`: a run ID (`run-` and a UUID), a batch ID (`batch-` and a
   UUID), an output ID (`{run_id}:{row}`) or a file path (an absolute path, or a
   name ending in `.png`, `.jpg`, `.jpeg` or `.webp`) in the text that no tool
   result and no user message of the conversation contains. Text: "This message
   names <quoted>, which no tool result in this conversation shows."
3. `UnbackedClaim`: a past or present-perfect submission, queuing, run or saving
   phrase from a closed table (`assistant/claims.rs`, data for **English and
   Italian only**, one entry per stem, lower-cased and matched at word starts),
   and the turn has no successful submission. Text: "No run was submitted in this
   turn." A result with `ok: true`, a `run_id` and `in_progress: true` (the
   submit results of #193) backs a "submitted" claim but not a "queued" or
   "started" claim: the table marks each stem with the strongest state it needs,
   and a "queued" or "started" stem is unbacked while every result is still
   `in_progress`. A language without a table entry is covered by rule 1 and by the run
   card showing nothing; that is a stated limitation.

The correction is appended, never merged into the model's text. Corrections are
recorded as audit rows with the fixed values of section 9: `tool` =
`harness.claim_check`, `tool_call_id` = `claim:{message_id}`, `decision` =
`automatic`, `validation_outcome` = `valid`, `decided_by` = `harness`,
`proposed_arguments` = `{message_id}`, `invocation_result` =
`{corrections: [Correction]}`. In `run_turn`, after the final model message is
persisted (`persist_terminal`) and before it is returned, `check` runs, the row is
appended (`ConversationStore::append_harness_record`) and a stream event is sent.
#199a calls `check` for the chat fallback and job B replies too.

**API and stream (new).** `AssistantMessageResponse` gains
`corrections: Vec<MessageCorrection>` (`{kind, text, quoted, created_at}`), filled
through a dedicated store query
(`ConversationStore::harness_records(conversation_id, "harness.claim_check", message_ids)`)
bounded by the number of messages the detail returns (at most 500), not through
`list_tool_audit`. The stream gains `correction`
`{conversation_id, user_message_id, message_id, kind, text, quoted}`, emitted
before `done`. The `AssistantStreamEvent` enum and the OpenAPI contract change
accordingly.

**Portal (new and changed).**

- `RunCard.svelte` (new, in `lib/assistant/`): one card per run ID from
  `submittedRunIds(tool, ok, result)` (existing in `run-outputs.ts`; add
  `submit_guided_variations`), showing the run ID, status, a live thumbnail and a
  link to the run. It is driven only by tool results (live and reloaded from the
  conversation) and by the existing run and output events, never by assistant
  text. A run that is not `completed` shows its status; it never shows an
  image before the backend lists an output.
- `tool-summary.ts`: `failureNote(tool, error)` returns one line, "Proposal
  rejected: <error>" for an invalid or failed call and "Not submitted: you
  rejected the proposal" for a rejection (error text from the server, at most
  160 characters, never rephrased). Simple mode shows it where it now hides a
  resolved call; advanced mode keeps showing the call.
- `WorkingIndicator.svelte` (new): "Working: <wording of the tool>" between a
  `tool_call` and its `tool_result` (the wording table already in
  `tool-summary.ts`). It sets `aria-busy`. It covers tool calls only; guided job
  waits have no indicator in this epic.
- The message component renders `corrections` under the text in a distinct,
  non-dismissible style, from the response and from the `correction` event.
- Keep the portal initial JS under 150 KB gzip.

**Tests.** Scenario: a failed `submit_run` followed by a "submitted" claim: the
message carries `no_run_submitted`, the audit has the row, no run card renders.
Scenario: a successful submission yields one run card that goes to completed with
a thumbnail through the fake backend's events. Unit tests for each rule, the
Italian phrase table, identifiers quoted from earlier tool results (no
correction), a model quoting a user-supplied ID, and corrections read for a
conversation with more than 200 audit rows. Component tests for the run card,
failure notes, the working indicator and corrections.

## Alternatives considered

- **Keep the open tool loop and strengthen prompts and catalogue.** Tried in
  effect by the current system prompt; the trial shows a small model does not
  follow it. A better prompt does not remove the failure mode, and it keeps
  structure under the model's control.
- **Per-phase tool sets** (the option the architecture notes left open). It makes
  the loop smaller but still lets the model choose workflow, layout and
  checkpoint, and it changes the visible tools mid-conversation. The guided
  pipeline removes the choice instead of narrowing it.
- **Force a `list_workflows` lookup before `propose_run`.** Fixes invention of
  workflow IDs only; the lost spec, the four-word prompt and the false claim
  remain.
- **Let the model choose the workflow from a catalogue** (as
  `/assistant/suggest` does). Acceptable for a user-requested suggestion that the
  portal shows for review, not for the default path of a small model. Suggestion
  stays as it is.
- **A larger model only.** Not available on the user's hardware and not a
  guarantee; the product must work with the model the user has.
- **A separate guided-mode conversation store, or new tables.** Reusing the
  messages, confirmations and audit tables keeps one source of truth and needs no
  migration; dedicated, bounded queries replace the capped `list_tool_audit`.
- **Questions for the kind of request and for a profile.** A `kind` question had
  no way to resolve a free-text answer without another model call, and a profile
  clash is a pack problem; both became a plain clarification and a `Blocked`
  message. Only the checkpoint is asked, with a structured answer.

## Consequences

- The chat becomes dependable with a small model and no tool calling. The price
  is less flexibility in guided mode: three workflows, no image-input flows, one
  structured question. Advanced mode (#199b) remains for everything else.
- Every choice is inspectable: the card lists each value with its source, the
  audit holds the interpretation, the wording and the corrections, and the spec
  version records how it was extracted.
- Latency grows by one or two model calls (job A, and job B for non-English
  input) before the first card; the plan and render steps are instant. Neither
  call carries tools or the full catalogue.
- The spec stays append-only and in the user's language; only the prompt is in
  English, with its coverage report.
- Costs: a new harness-only tool and argument mechanism, a provider option
  (`response_schema`), one additive profile field, new events and a new setting.
  The binary grows by code only; no dependency is added. Measure the binary-size
  row after each merge.
- Risks: job A may still mis-read a long description on a small model (the card is
  editable and the `NoElements` guard stops the empty case); `qwen3:8b` thinking
  may be slow on a constrained call (#197 records the measurement and may ask for
  a non-thinking mode on the native API).
- Known limitations: the claim-phrase table covers English and Italian only (rule
  1 covers the trial's failure in any language); card text, labels and notes are
  English; the SD 1.5 layouts are not tied to the SD 1.5 profile; a mislabelled
  language with ASCII-only text is not detected; between #199a and #199b the free
  tool loop is unreachable, so they are released together; a wait for job A or job
  B shows no working indicator.
- Not decided here and not implemented: model recommendations (#202, #206),
  remote LLM providers (ADR 0005, #208), spec review of the generated images in
  chat, sketch and inpaint flows in guided mode, translating the interface, and a
  remembered default checkpoint across conversations.
