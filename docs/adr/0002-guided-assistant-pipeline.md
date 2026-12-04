# ADR 0002: Guided assistant pipeline for small local models

- **Status:** Accepted
- **Date:** 2026-12-04
- **Scope:** How the chat assistant turns a description into a confirmed batch
  of runs with a small local model. Implementation is tracked by
  [#197](https://github.com/eemaldi/genaimage/issues/197),
  [#198](https://github.com/eemaldi/genaimage/issues/198),
  [#199](https://github.com/eemaldi/genaimage/issues/199) and
  [#200](https://github.com/eemaldi/genaimage/issues/200); nothing in this
  record is implemented yet unless it says "existing".

> Numbering note: the issue tracker calls this record "ADR 0002". The directory
> already holds [0002-comfyui-image.md](0002-comfyui-image.md); the two have
> different file names and this one is referred to by its title and file name.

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
decision and the contracts of the four issues that implement it. It builds on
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
| Interpret | **LLM job A** | The user's message and, to revise, the current spec | `Interpretation`: language, intent, kind, spec elements, aspect ratio, count |
| Select | Harness | Interpretation, catalogue | Workflow, layout, checkpoint, profile, count |
| Word | **LLM job B** (only when the language is not English) | Spec text and harness facts | English prompt phrases and one reply in the user's language |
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
  revisions, seeds or upload IDs, and never chooses an image input.
- The text and vision roles never fall back to each other. Guided mode uses only
  the text role and needs no tool calling: its requests carry no `tools`.

### 2. LLM job A: interpret

One JSON object, requested with a JSON schema (`ChatRequest.response_schema`,
new) so that small models stay on shape. The harness still validates every
field, because a server may ignore the schema.

```json
{
  "language": "it",
  "intent": "new",
  "kind": "character",
  "deliverable": "portrait",
  "name": "Flann",
  "aspect_ratio": {"width": 2, "height": 3},
  "count": 4,
  "intro": "Ho letto la descrizione: controlla la scheda e confermala o modificala.",
  "spec": {
    "summary": "...",
    "elements": [{"category": "clothing", "description": "...", "requirement": "mandatory"}],
    "palette": [{"name": "brick red", "role": "primary"}],
    "views": [],
    "style_notes": "...",
    "avoid": ["modern clothes"]
  },
  "prompt": null
}
```

- `language` is the lowercase primary language subtag of the user's message
  (`"it"`), or `"und"` when unsure.
- `intent`: `new` (a fresh request), `revise` (change the character in focus,
  for example "make the gambeson darker"), `more` (the same request with new
  seeds, for example "another four") or `other` (a question or chat).
- `kind`: `character`, `image` (a plain prompt for a picture) or `unclear`.
  `deliverable`: `portrait`, `turnaround` or `unspecified`.
- `aspect_ratio` and `count` are set only when the user stated them; otherwise
  `null`. A ratio is two integers from 1 to 64, reduced by their greatest common
  divisor. `count` is 1 to 16.
- `spec` is present only for `kind: character` with intent `new` or `revise`.
  Element `id` is optional: for a revision the model returns the id of an
  element it keeps or changes, and the harness assigns a slug to every other
  element (derived from the category and the first words of the description,
  unique within the spec). `requirement` is `mandatory` for something the user
  states as a fact about the character, `flexible` for "maybe", "optional" or
  "any", `unspecified` otherwise. Palette entries are colour **names**, never hex.
  `avoid` lists what the user does not want.
- `prompt` is present only for `kind: image`: the user's own prompt text.
- `intro` is at most 240 bytes of plain prose in the user's language that only
  introduces the card that follows. It states no result.

Validation and failure rules:

- A malformed object gets one repair attempt (the parse error and a schema
  reminder are added to the request); a second failure is
  `ExtractError::Malformed`, shown as "I could not read a structured request
  from that message. Nothing was saved." Job A is never retried further.
- An invalid item (unknown category, duplicate id, over-long text) is dropped and
  reported in `dropped`; it is never fixed up.
- A description of at least 200 characters that yields no element is
  `ExtractError::NoElements`: the harness shows the problem and opens no card.
  A shorter description may legitimately have none.
- The input is bounded: a message over 8 KiB, or a current spec over 8 KiB in a
  revision, is refused with an actionable message. Nothing is truncated.
- What job A sees: the system template `spec_extract`, the schema, the user's
  message and (revisions only) the character in focus with its full current spec
  and element ids. It sees no catalogue, no history and no tools.

### 3. Deterministic selection

Selection is a pure function of the interpretation, the catalogue and the
conversation's earlier choices. It lives in `assistant/guided/select.rs` and is
unit tested without a model.

**Workflow from kind.** Guided mode supports exactly these workflows, matched by
pack and id so that a user workflow with the same id cannot take their place:

| Reading | Workflow | Prompt source |
| --- | --- | --- |
| `kind: character`, `deliverable: portrait` or `unspecified` | `character-art` / `character-portrait` | Rendered from the spec (#198), template `concept-art` |
| `kind: character`, `deliverable: turnaround` | `character-art` / `character-turnaround` | Rendered from the spec, template `turnaround` |
| `kind: image` | `core` / `text-to-image` | The user's own text (job B words it when the language is not English) |
| `kind: unclear` | Ask (`question: "kind"`) | None |

`character-sketch-to-image` and `character-inpaint` need an image the user
chooses, so guided mode does not offer them; the Generate page and advanced mode
do. A required workflow that is not installed or is unavailable stops the turn
with a message that names it and lists the installed workflow IDs. The harness
never falls back to another workflow.

**Layout from the requested aspect ratio, nearest preset stated explicitly.**

1. Candidates are the workflow's presets whose `preset_info.kind` is `layout`
   and that set integer `width` and `height`. A layout may declare
   `profiles = [...]` (new) naming the checkpoint profiles it is sized for. If
   the selected checkpoint has profile *P*, layouts that name *P* are the only
   candidates when any exist; otherwise only layouts that name no profile are.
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
4. More than one: the harness asks (`question: "checkpoint"`) and never picks.
   The user's structured answer is the choice. Within one conversation, the
   checkpoint of the latest confirmed guided submission is reused while it is
   still installed (`earlier_choice`), so "another four" does not ask again.
5. A checkpoint named by an exact file name in the user's message is validated
   against the installed list; an unknown name is an error that lists the
   installed names.
6. The profile is the single profile of the pack that matches the chosen
   checkpoint, applied with its revision pinned (source `pack`). No match: none.
   More than one match: ask (`question: "profile"`).

**Count and seeds.** `count` from the reading, else 4 (`GUIDED_DEFAULT_COUNT`),
at most `VARIATION_ITEM_CAP` (16). Seeds are never chosen: the batch uses
`sweep: {count}` and the existing derivation from the confirmation ID, so the
card shows exactly the seeds that run.

**Source labels.** Every harness choice carries one source, shown on the card
next to the value:

| Source | Meaning |
| --- | --- |
| `user` | The user typed it, answered a question, or edited it on the card |
| `harness_rule` | A named deterministic rule (`rule` holds its name) |
| `only_candidate` | The only installed checkpoint |
| `earlier_choice` | The user's earlier answer in this conversation |
| `model_reading` | The model's reading of the user's words (ratio, count, kind) |
| `model_wording` | Model wording of the user's text for the prompt |
| `pack` | Pack data (profile, layout, template) |
| `workflow_default` | The workflow's own default |

A value the user edits on the card is re-labelled `user` by the preview, which
compares each submitted value with the one the harness proposed.

### 4. LLM job B: wording

Runs only when `language` is not `en` (including `und`). It exists because the
image models read English and the user's record stays in the user's language.

- Input: the system template `guided_wording`, the language, the *slots* (spec
  summary, element texts by id, palette names, avoid items, style notes; or the
  single `prompt` of a plain image) and the *facts* the reply may mention
  (`situation`, workflow and layout labels, checkpoint name, count, the elements
  omitted by the budget, or the options of a question).
- Output: `{"wording": {...}, "reply": "..."}`. `wording` maps each slot to an
  English prompt phrase of at most 160 bytes on one line, keyed by the element
  id or palette name it came from. The harness uses a phrase only for a key that
  exists; an unknown or missing key is dropped with a note and that slot keeps
  the user's own words, reported as `wording: original`.
- `reply` is at most 400 bytes of prose in the user's language that introduces
  the proposal or asks the one question. It must not start a line with a list
  marker or number (no menus), contain an identifier or path, or claim that
  anything was submitted or saved. A reply that fails these checks, a failed
  call or an unparsable answer is replaced by the English fallback text of the
  situation. The flow is never blocked by job B.
- For `en` the step is skipped, the original text is the wording, and the
  introduction of the proposal is the English fallback text (the introduction of
  the spec card is always job A's `intro`).

### 5. The compact catalogue and the context window

The harness holds a `Catalogue` (installed workflows, their layouts, installed
checkpoints with profiles, the character in focus) and renders it as plain text.

- Guided steps see only what they need. Job A sees the character in focus and
  nothing else; job B sees only its facts. The full catalogue text is injected
  into the *guided chat fallback* (`intent: other`, no tools, so that "what can I
  make?" is answered from facts) and into *advanced mode* (where it replaces the
  habit of calling `list_workflows` first).
- It is built on every turn and sent as a second `ChatMessage::System` after the
  conversation's stored system prompt. It is never stored in the conversation,
  because checkpoints and workflows change.
- Format: one line per workflow (`id: title; layouts id WxH, ...`), one line for
  the installed checkpoints with their profile ids, one for the character in
  focus. In guided mode it carries no revision hashes (the harness pins them); in
  advanced mode it carries the workflow revision and profile revision the tools
  need, never shortened. A typical catalogue is under 1 KiB.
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
- The doctor `llm.context` check sizes the fixed part of each guided request
  (jobs A and B, the chat fallback) and the advanced first turn with the same
  estimate, so it cannot disagree with the runtime. Targets: job A about 2k
  tokens before the message, job B about 1k, the chat fallback about 3k, the
  advanced first turn about 8k (5.6k plus the catalogue). Together with the 2048
  reserved for the answer, guided mode needs an 8k window; advanced mode about
  16k.

### 6. Modes: when the free tool loop remains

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
- The doctor gains an `assistant.mode` check that names the mode and, in advanced
  mode, fails a text model that lacks tool calling. Guided mode must not require
  it.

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
- Prose the user reads in chat (introductions, questions, proposals, answers in
  the chat fallback) follows that language. Job A writes `intro`; job B writes
  `reply`; the fallback chat model replies in the language of the user's last
  message (the system prompts say so).
- Interface text stays English (UK): cards, labels, source tags, run cards,
  corrections and the fallback texts. Translating the interface is out of scope.
- The prompt sent to the image model is English wherever job B succeeded. The
  user's own text is always kept in the spec; the card shows the user's words and
  the prompt phrase side by side. A failed wording is said, not hidden.

### 9. The existing confirmation protocol, without a bypass

The guided pipeline authors tool calls; it never calls a writer itself.

1. Proposals are persisted as an assistant message whose `model` is the reserved
   author `genaimage-guided` (`HARNESS_AUTHOR`) and whose content carries the
   `ToolCall`. They then pass through the unchanged `process_tool_calls`:
   argument validation, the upload scan, `preview_for`,
   `create_confirmation`, the `confirmation_required` event and the paused turn
   (`awaiting_confirmation`).
2. Decisions use the unchanged endpoint
   (`POST .../confirmations/{confirmation_id}`): `confirm`, `edit` or `reject`,
   each bound to the `preview_token` of the preview the user saw; a stale token
   is refused; a decision is single use; a new user message while a confirmation
   is pending is 409.
3. The confirmation ID is the idempotency key of the character write and of the
   batch; seeds derive from it. A replay writes nothing.
4. An interrupted invocation settles as `outcome_unknown` and is never invoked
   again. A failed or unknown outcome ends the pipeline for that turn with the
   tool's own error (which names what was written); the harness never retries.
5. Harness-only tools are hidden from the model (`AssistantTool::model_visible`,
   new) and refused if a model names them, so a model cannot forge harness
   provenance in advanced mode.
6. Spec cards are `compact` (append-only); run cards are `full`. The harness
   never submits a run, never writes a spec and never attaches an image without
   a decision.
7. Pipeline continuation after a decision (`continue_after_tool_calls` for a
   harness-authored message):

   | Decided tool | Outcome | Next |
   | --- | --- | --- |
   | `create_character`, `update_character_spec` | confirmed and written | Select, word, render, propose `submit_guided_variations` |
   | `submit_guided_variations` | confirmed | End of turn. No prose; the run cards are the answer |
   | any | rejected | End of turn: "Nothing was saved." (or "submitted") |
   | any | failed or `outcome_unknown` | End of turn with the tool's error; no retry |

   A confirmed `create_character` still leaves the next proposal to the user:
   the second card (`submit_guided_variations`) is a new confirmation, so one
   confirmation never authorises two writes.

### 10. Chat claims are backed by tool results

- Run cards come from tool results and live events, never from assistant text
  (#200). A message that claims a submission, run, output or location without a
  matching successful tool result in the conversation gets a visible correction
  attached by the server. The model text is never edited or removed.
- Three deterministic checks (details in the [#200 contract](#200-back-every-chat-claim-with-a-tool-result)):
  (1) *failed submission*, language independent: the turn made submission-class
  calls and none succeeded; (2) *identifier*: an ID or path in the text that no
  tool result or user message of the conversation contains; (3) *claim phrase*: a
  closed table of past-tense submission phrases per language (English and Italian
  first), only when the turn has no successful submission.
- In guided mode the harness writes no prose after a submission, and job B's
  `reply` passes the same checks, so a claim can only come from a tool result.

### 11. Degradation

| Failure | Behaviour |
| --- | --- |
| Text role missing or unreachable | The existing 503 `assistant-unavailable` before any request |
| `ContextWindow` | Terminal `error` event with the verbatim text; nothing sent |
| Job A malformed twice | Message "could not read ...; nothing was saved"; no card |
| `kind: unclear` | One question (`kind`) with two options; no guess |
| Job B fails or violates its limits | English fallback text; original wording used and said |
| Checkpoint ambiguity | One question (`checkpoint`); no guess |
| No checkpoint, workflow missing, ComfyUI unreachable | Blocked message; no substitution |
| Workflow or profile changed before the decision | Existing 409 on the decision; nothing submitted |
| `more` after the workflow changed | Say so, then build a fresh plan and a new card; never rebuild from current data silently |

## Follow-up contracts

Conventions for every contract below:

- "New" and "existing" are marked. Types are Rust in `genaimage-core` unless
  stated; the HTTP types live in `genaimage-api/src/assistant.rs` and reuse the
  `serde` shapes shown. Regenerate `docs/api/openapi.json` and
  `apps/portal/src/lib/api/schema.d.ts` with the commands in `AGENTS.md`;
  never merge them by hand.
- Any change to a shipped prompt text appends the SHA-256 of the new text to
  `DEFAULT_HASH_HISTORY` and keeps every earlier entry; a new shipped template
  is added to `shipped_defaults()` and gets a one-entry history. #197 and #199
  both add templates, so the second to merge resolves the array length and the
  list by the merge rule in the [architecture](../architecture.md#assistant-prompt-upgrades).
- No migration is needed by any contract. Guided and corrective records reuse the
  append-only `assistant_tool_call_audit` table with `tool` names under
  `harness.` (see #199 and #200).
- Suggested order: #197's `CharacterSpec.avoid` change first (a small first
  commit that #198 rebases onto), then #197, #198 and #200 in parallel, then #199.
  The shared constant `SUBMISSION_TOOLS` is created by whichever of #199 and #200
  merges first and extended by the other.
- #193 edits `orchestrator.rs`, `tools.rs`, the `genaimage-llm` crate and the
  doctor at the same time. #197 (`response_schema` in the provider) and #199
  (doctor, tool registry) rebase onto it; none of them redefines #193's errors.

### #197: Turn a description into a structured character spec

**Owns job A in full**, including the request-reading fields, because they come
from one model call that #199 consumes. Code: `crates/genaimage-core/src/characters.rs`,
`assistant/extract.rs` (new), `assistant/tools/characters.rs`, `extensions.rs`,
`llm_context.rs`, `crates/genaimage-llm`, `genaimage-api`, the server route and
the portal.

**What the step sees.** The `spec_extract` system template; `response_schema`;
one user message:

```json
{"message": "<the user's text, at most 8 KiB>",
 "focus": null}
```

For a revision `focus` is
`{"character": {"id": "...", "name": "Flann", "spec_version": 3}, "spec": {<the whole current CharacterSpec with element ids>}}`.
Nothing else: no tools, history, catalogue or revisions.

**What it returns (new).**

```rust
// assistant/extract.rs
pub struct Interpretation {        // serde: deny_unknown_fields, snake_case
    pub language: String,          // ^[a-z]{2,3}$ ; "und" when unsure
    pub intent: Intent,            // new | revise | more | other
    pub kind: Kind,                // character | image | unclear
    pub deliverable: Deliverable,  // portrait | turnaround | unspecified
    pub name: Option<String>,      // validated by characters::validate_name
    pub aspect_ratio: Option<AspectRatio>,  // {width, height}: 1..=64 each, gcd-reduced
    pub count: Option<u8>,         // 1..=16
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
    pub dropped: Vec<DroppedItem>,         // { path: "spec.elements[3]", reason }
}
pub enum ExtractError { InputTooLarge, Malformed(String), NoElements, Provider(HarnessError) }
pub async fn extract(
    binding: &LlmRoleBinding,
    templates: &PromptTemplates,
    input: ExtractInput,                   // { message: String, focus: Option<ExtractFocus> }
) -> Result<Extraction, ExtractError>;
```

Validation (all new): the `ExtractedSpec` becomes a `CharacterSpec` only after
`CharacterSpec::validate` passes; elements the model returned with an `id` that
is not in `focus.spec` are given a fresh slug; `kind: character` with intent
`new` or `revise` and no `spec` is `Malformed`; `kind: image` with intent `new`
and no `prompt` is `Malformed`; `NoElements` when the message has 200 or more
Unicode scalar values (`DETAILED_DESCRIPTION_CHARS`) and the spec has no element.
One repair attempt on a parse or schema failure, none after that.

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
`removed`, `reordered` like `views`), the compact previews (a `warnings` array
with `{"code": "no_elements", "message": "..."}` when a spec has no element, for
both `create_character` and `update_character_spec`, in every mode), the API
and portal types, `docs/api.md` and the Characters section of
`docs/architecture.md`.

**Tool names.** No new model-visible tool. Existing `create_character` and
`update_character_spec` carry the extracted spec; in guided mode the harness
authors the call (#199) with `note` set to
`"Extracted by <model> from the user's message; confirmed by the user."`.

**Prompt.** New template `spec_extract` (`SPEC_EXTRACT_TEMPLATE`), default text
`DEFAULT_SPEC_EXTRACT_PROMPT`, added to `shipped_defaults()` and
`DEFAULT_HASH_HISTORY`. It states the field meanings, the mandatory, flexible and
unspecified rule, "colour names, never hex codes", "write nothing that the user
did not say", the language rule and the output shape. The `system` template does
not change unless its text names spec fields; if it does, append its hash.

**API (new).** `POST /api/v1/assistant/extract-spec`:

```json
{"description": "<at most 8000 characters and 8 KiB>", "focus": {"id": "...", "spec_version": 3}}
```

returns `ExtractSpecResponse {model, template: AssistantPromptTemplate, interpretation, spec, dropped, applied: false}`
(the `AppliedFalse` marker of `SuggestWorkflowResponse`). Statuses follow
`/assistant/suggest`: 503 role unavailable, 422 input too large or `NoElements`
(problem field `elements`), 422 with the `ContextWindow` text, 502 for a
malformed answer. It writes nothing. Add the `genaimage-api` client method
`assistant_extract_spec`.

**Portal.** A `create_character` or `update_character_spec` confirmation card
shows the spec as an editable compact card (reuse
`routes/characters/SpecEditor.svelte`, and its `spec.ts` types gain `avoid`):
mandatory, flexible and unspecified elements, palette names, style notes and the
avoid list, the `warnings` of the preview, and the model's `dropped` notes. Edits
are sent as an `edit` decision with replacement `arguments`, which the existing
protocol re-previews.

**Tests.** `crates/genaimage-server/tests/assistant_scenarios.rs` and the fake LLM:
(1) `flann_description_reaches_a_compact_card`: a fixture description
(`tests/fixtures/flann-description.en.txt`, written from the ten mandatory
elements of the trial: build, hair, eyes, earrings, gambeson, trousers, knee
guards, shoes, chainmail and maul, plus palette names, style and things to
avoid) through `extract` and `create_character`; the card lists the mandatory
elements, palette names and avoid items, and the saved spec equals the confirmed
card. (2) Zero elements for a 200-character description: `NoElements`, no card,
nothing written. (3) Core unit tests for `avoid` validation and byte-identical
serialisation of a spec without it. (4) Opt-in live test (`GENAIMAGE_LIVE_LLM=1`,
`qwen3:8b`): at least 8 of the 10 mandatory elements; record the measured
latency in `docs/testing.md`.

### #198: Render prompts from the spec in the core

Deterministic; no LLM. Code: `crates/genaimage-core/src/prompt_render.rs` (new),
`checkpoint_profiles.rs`, `workflow.rs` (`PresetInfo`), `pack.rs` validation
(`pack_problems`), the server `routes/characters.rs`, `genaimage-api`, the pack
files and the portal.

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
   the estimated tokens the positive and, separately, the negative prompt may
   use for that checkpoint. `revision()` includes the key only when it is set, so
   every existing profile revision is unchanged. The shipped profiles set it
   (proposed: 150, two CLIP chunks of 75 tokens; #198 may tune it and records
   why in `docs/packs.md`). `estimate_clip_tokens` is conservative: each run of
   letters or digits counts `ceil(len / 4)` tokens, each punctuation mark one.
   No profile or no `prompt_tokens`: no budget, nothing is dropped, `budget`
   fields are `None`, and the report still gives the used estimate.
5. Fitting is by strict priority prefix: items are added in order until one would
   exceed the budget (frame text included); that item and every later one are
   omitted with `over_budget`. Nothing is truncated inside an item. Mandatory
   elements are dropped last; if one is omitted, `complete` is `false` and the
   card shows a warning.
6. The template's fixed text counts toward the budget. Both pack templates
   declare the same variables so every class has a slot: `subject`, `mandatory`,
   `flexible`, `style`, `palette`, `view` (turnaround may fold the first three
   into `detail`). `view` is the request's `view`, else the first of
   `spec.views`, else the template default (`wording: template_default`).
7. Values are inserted verbatim by `Template::render` (existing); the renderer
   only builds them.

**Pack changes.** `workflows/packs/character-art/templates/concept-art.toml` and
`turnaround.toml` (add `style`, keep `{{...}}` rules); `checkpoints.toml`
(`prompt_tokens`); `character-portrait` and `character-turnaround` manifests mark
their `-sd15` layouts with `profiles = ["sd15"]` in `preset_info`.
`PresetInfo` gains `#[serde(default, skip_serializing_if = "Vec::is_empty")] profiles: Vec<String>`
(profile ids), documented in `docs/workflow-manifest.md` and
`docs/schemas/workflow-manifest.v2.json`; `pack_problems` reports a listed id
that the pack does not define, so validate, doctor and listings agree. #199
consumes `profiles`.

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
budget, colour words without hex, the avoid list in the negative; an over-long
spec drops flexible items first and reports each as `over_budget`; no budget when
no profile; the output is a pure function of its inputs. Server: the endpoint,
including 409 and 404. Pack validation: the `profiles` cross-check.

### #199: Guide chat from description to a confirmed four-seed batch

Owns the pipeline, selection, job B, the catalogue, the mode setting and the
harness tool. Code: `crates/genaimage-core/src/assistant/guided/` (new:
`mod.rs`, `catalogue.rs`, `select.rs`, `wording.rs`, `tool.rs`, `messages.rs`),
`assistant/service.rs`, `assistant/tools.rs`, `assistant/prompts.rs`,
`config.rs` and `config/settings.rs`, `doctor.rs`, `llm_roles.rs` (only to let
guided mode proceed without the tools capability), `genaimage-api`, the server
routes and the portal.

**Catalogue (new).**

```rust
pub enum AssistantMode { Guided, Advanced }         // config: assistant.mode
pub struct Catalogue {
    pub workflows: Vec<CatalogueWorkflow>,          // { id, pack, title, revision, guided, layouts }
    pub checkpoints: CheckpointList,                // Installed(Vec<InstalledCheckpoint>) | Unavailable(String)
    pub character: Option<CatalogueCharacter>,      // { id, name, latest_spec_version, element_count, mandatory_count }
}
pub struct CatalogueLayout { pub preset: String, pub label: String, pub width: u64, pub height: u64, pub profiles: Vec<String> }
pub struct InstalledCheckpoint { pub name: String, pub profile: Option<ProfileRef> }   // ProfileRef { id, label, revision }
impl Catalogue {
    pub async fn load(harness: &Harness, focus: Option<&CharacterLink>) -> Result<Self>;
    pub fn render(&self, mode: AssistantMode) -> RenderedCatalogue;   // { text, estimated_tokens, omitted: Vec<String> }
}
```

`CATALOGUE_MAX_BYTES = 6144`; omission order and markers as in section 5. In
`request_from_conversation` the rendered catalogue is a second
`ChatMessage::System` after the stored system prompt (advanced mode and the guided
chat fallback); `first_turn_request` includes it so the doctor sizes it. The
character in focus is the explicit `focus` of the message, else the character
last written in this conversation (from the audit), else none.

**API (new).** `GET /api/v1/assistant/catalogue?mode=guided|advanced` returns
`{mode, text, estimated_tokens, omitted}`: what the model is sent, for
inspection. `SendAssistantMessageRequest` gains
`focus: Option<{character_id: String}>` and
`answer: Option<{question: "kind"|"checkpoint"|"profile", choice: String}>`
(`choice` is `character` or `image`, an exact checkpoint name, or a profile id;
the server checks it against the options it recomputes and answers 422 listing
them when it is not one; `content` still carries the visible text of the reply).
`AssistantMessageResponse` gains `question: Option<GuidedQuestion>` on the newest
message only while a question is pending; `GuidedQuestion {question, options:
[{value, label, note?}]}`. The stream gains two events, both added to
`AssistantStreamEvent` and the OpenAPI contract: `step`
`{conversation_id, user_message_id, step: "interpret"|"select"|"word"|"render"|"propose", status: "started"|"done"|"skipped", note?}`
for a working indicator, and `question` `{conversation_id, user_message_id, message_id, question, options}`.
Settings gain `assistant.mode`; the Settings page shows it.

**What each step sees and returns.**

1. *Entry.* `ConversationService::send_message_with` branches on `AssistantMode`
   in the supervisor, before `request_from_conversation`. Guided runs
   `guided::run_turn`; advanced runs the existing `run_turn`. Pending-confirmation
   checks, the lease, cancellation, the attachment note and the 409 rules stay
   as they are. A structured `answer` skips job A and re-runs selection.
2. *Interpret.* `assistant::extract::extract` (#197) with the user's message and
   the focus spec. The result is stored as an audit row: `tool` =
   `harness.interpret`, `tool_call_id` = `interpret:{user_message_id}`,
   `decided_by` = `harness`, `proposed_arguments` = the `Interpretation`,
   `invocation_result` = `{model, template_sha256, dropped}`. Intents:
   `new` and `kind: character` propose `create_character`; `revise` proposes
   `update_character_spec` with `based_on` the focus character's latest version;
   `more` re-proposes the latest confirmed guided batch (same effective
   arguments, new confirmation, so new seeds); `other` goes to the chat
   fallback; `kind: image` with intent `new` goes straight to *Select*, and
   `kind: unclear` asks the `kind` question.
3. *Spec card.* The harness persists the assistant message (author
   `genaimage-guided`, text = `intro`, one `ToolCall` named `create_character` or
   `update_character_spec`) and calls `process_tool_calls`. The pause and the
   `confirmation_required` event are the existing ones.
4. *Continue.* `continue_after_tool_calls` branches on the source message's
   author. For a harness author it calls `guided::continue_after`, which maps the
   decided tool as in section 9 and reads the written `character_id` and
   `spec_version` from the tool result. `kind: image` has no spec card and goes
   straight to *Select*.
5. *Select.* `select::plan(&Catalogue, &Interpretation, &Conversation) -> PlanOutcome`:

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

   The parameter names of the three guided workflows are a constant table
   (`character-portrait`, `character-turnaround`: `checkpoint`, `prompt`,
   `negative_prompt`, `seed`; `text-to-image`: `checkpoint`, `positive_prompt`,
   `negative_prompt`, `seed`, `width`, `height`). The plan holds no prompt yet.
6. *Word.* `wording::word(...)` (job B) when `language != "en"`: input
   `{language, slots, facts}`, output `{wording, reply}` as in section 4. It
   appends an audit row `harness.reply` (`model`, `template_sha256`, whether the
   fallback was used).
7. *Render.* Characters: `Harness::render_character_prompt` (#198) with the
   pinned workflow revision, the chosen checkpoint and the wording; the positive
   and negative text go into `parameters`. Plain images: the positive prompt is
   the user's `prompt` (or its wording), the negative is the workflow default.
8. *Propose.* The harness authors `submit_guided_variations` (below), persists
   the message (text = `reply` or the English fallback) and opens a `full`
   confirmation. A `Question` ends the turn with a message and a `question`
   event, and records `harness.plan` (`invocation_result` =
   `{state: "question", question, options}`); a `Blocked` ends it with the
   message and records `{state: "blocked", reason}`; a proposal records
   `{state: "card", tool_call_id}`. The latest `harness.plan` row, with no later
   user message, says whether a question is pending, so no new table is needed.
   A free-text message while a question is pending is a new request and
   abandons the question; only a structured `answer` resolves it.

**The harness tool (new): `submit_guided_variations`.** Registered with the
other built-ins in `builtin_assistant_tools`, `requires_confirmation: true`,
`ConfirmationTier::Full`, `model_visible() == false`
(`AssistantTool::model_visible`, new, default `true`; `tool_definitions` filters
on it and `process_tool_calls` treats a model-named hidden tool as unknown). Its
arguments are `submit_variations`'s plus `guided`:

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
            "reading": {"aspect_ratio": {"width": 2, "height": 3}, "language": "it"}}}
```

`preview_for` runs the existing `submit_variations` preview (every item, shared
values with their sources, the profile pin, the character, inherited inputs, the
derived seeds) and adds `guided`: the selections, each re-labelled `user` when its
value in `arguments` differs from the proposed one, `prompt_edited` (the prompt no
longer equals `guided.rendered.positive`), the coverage report and the aspect
ratio statement. It is deterministic from the arguments and the confirmation ID.
`invoke` delegates to the same code as `submit_variations` (extract its body into
`pub(super)` functions; do not copy it), so batch creation, the
idempotency key, replay and `outcome_unknown` are identical, and returns the same
result shape. `submit_guided_variations` is added to `SUBMISSION_TOOLS`.

**Prompts.** `system` changes (advanced mode: "the catalogue message lists the
installed workflows, layouts and checkpoints; use it instead of guessing", "reply
in the language of the user's last message; tool names, ids and values stay
exactly as they are", "propose as soon as the request is complete; ask one
specific question when something is missing; never offer a numbered menu"); append
its hash. New templates `guided_chat` (the chat fallback: no tools, same
language and no-menu rules, "you cannot start runs or save characters from this
chat; the user does that from the cards") and `guided_wording` (job B); each with a
one-entry history.

**Doctor and guard.** `ConversationService::guided_requests(model)` returns the
fixed part of the job A, job B and chat fallback requests; the `llm.context`
check reports the largest next to the advanced `first_turn_request`, for the
configured mode. `assistant.mode` check as in section 6. Guided mode passes the
text role without the tools capability.

**Portal.** The chat home's starters ("Create character art", "Generate from a
prompt") fill the composer, they do not choose a workflow. Quick-reply buttons for
a pending `question` send `answer`. The `submit_guided_variations` card renders
like `submit_variations` plus the `guided` block: a table of every choice with its
source badge and rule, the requested versus used layout, the coverage report
(included and omitted items, with reasons, the token budget) and the prompt
next to the user's own words. The `step` events drive the working indicator
(#200's component).

**Tests** (`assistant_scenarios.rs`, fake LLM, fake ComfyUI): (1) the Flann
description in Italian reaches the spec card on the first user message; two
confirmations later exactly four runs exist, pinned to the reviewed workflow
revision and keyed by the confirmation ID; the replies are Italian; at most three
user turns (one message, two decisions). (2) Two installed checkpoints: a
`question` event, no run, no card until the answer; the answer creates the card;
neither is ever picked by the harness. (3) Rejecting either card creates no
character and no run. (4) `intent: revise` produces a diff card and a new spec
version; `more` produces a new card with new seeds. (5) A workflow changed before
the decision is the existing 409. (6) `ContextWindow` holds with the catalogue
(a window one token too small refuses before anything is sent). (7) A text model
without the tools capability completes the flow in guided mode and is refused in
advanced mode. (8) Opt-in live test with `qwen3:8b` against fake ComfyUI.
Unit tests: layout by integer ratio comparison (ties, SD 1.5 profile filter, no
layouts), checkpoint rules, catalogue cap and omission lines.

### #200: Back every chat claim with a tool result

Independent of #199 and works in both modes. Code: `crates/genaimage-core/src/assistant/claims.rs`
(new), `assistant/service.rs` (`run_turn`), `assistant/store.rs`,
`genaimage-api`, the server conversation routes and
`apps/portal/src/lib/assistant/`.

**What the checker sees and returns (new).**

```rust
pub const SUBMISSION_TOOLS: &[&str] =
    &["submit_run", "submit_variations", "rerun_with_changes"];   // #199 adds submit_guided_variations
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
   phrase from a closed table (`assistant/claims.rs`, data per language, English
   and Italian first, one entry per stem, lower-cased and matched at word
   starts), and the turn has no successful submission. Text: "No run was
   submitted in this turn." A language without a table entry is covered by rule 1
   and by the run card showing nothing.

The correction is appended, never merged into the model's text. Corrections are
recorded as audit rows: `tool` = `harness.claim_check`, `tool_call_id` =
`claim:{message_id}`, `decided_by` = `harness`, `proposed_arguments` =
`{message_id}`, `invocation_result` = `{corrections: [Correction]}`. In
`run_turn`, after the final model message is persisted (`persist_terminal`) and
before it is returned, `check` runs, the row is appended and a stream event is
sent.

**API and stream (new).** `AssistantMessageResponse` gains
`corrections: Vec<MessageCorrection>` (`{kind, text, quoted, created_at}`),
filled by reading the `harness.claim_check` rows of the conversation (bounded to
the same 500 messages the detail already reads). The stream gains `correction`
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
  `tool-summary.ts`); #199 reuses it for `step` events. It sets `aria-busy`.
- The message component renders `corrections` under the text in a distinct,
  non-dismissible style, from the response and from the `correction` event.
- Keep the portal initial JS under 150 KB gzip.

**Tests.** Scenario: a failed `submit_run` followed by a "submitted" claim: the
message carries `no_run_submitted`, the audit has the row, no run card renders.
Scenario: a successful submission yields one run card that goes to completed with
a thumbnail through the fake backend's events. Unit tests for each rule, the
Italian phrase table, identifiers quoted from earlier tool results (no
correction), and a model quoting a user-supplied ID. Component tests for the run
card, failure notes, the working indicator and corrections.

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
  migration.

## Consequences

- The chat becomes dependable with a small model and no tool calling. The price
  is less flexibility in guided mode: three workflows, no image-input flows, a
  fixed set of questions. Advanced mode remains for everything else.
- Every choice is inspectable: the card lists each value with its source, the
  audit holds the interpretation, the wording and the corrections, and the spec
  version records how it was extracted.
- Latency grows by one or two model calls (job A, and job B for non-English
  input) before the first card; the plan and render steps are instant. Neither
  call carries tools or the full catalogue.
- The spec stays append-only and in the user's language; only the prompt is in
  English, with its coverage report.
- Costs: a new harness-only tool, a provider option (`response_schema`), two
  additive manifest and profile fields, new events and a new setting. The binary
  grows by code only; no dependency is added. Measure the binary-size row after
  each of the four merges.
- Risks: job A may still mis-read a long description on a small model (the card is
  editable and the `NoElements` guard stops the empty case); `qwen3:8b` thinking
  may be slow on a constrained call (#197 records the measurement and may ask for
  a non-thinking mode on the native API); the claim phrase table covers few
  languages (rule 1 covers the trial's failure in any language).
- Not decided here and not implemented: model recommendations (#202, #206),
  remote LLM providers (ADR 0003, #208), spec review of the generated images in
  chat, sketch and inpaint flows in guided mode, translating the interface, and a
  remembered default checkpoint across conversations.
