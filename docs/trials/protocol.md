# New-user trial protocol

This protocol measures whether a new user can get a recognisable character
image from GenAImage through the chat alone. It is the test behind the exit
gate in #210. Anyone can run a trial from this page alone. Record each result
in [results.md](results.md).

Nothing leaves the machine. Notes, timings, survey answers and images stay on
the trial machine and in the trial folder. There is no telemetry and no upload.
Identify the participant only as `P1`, `P2`, and so on. Never record a name or
an e-mail address in `results.md`.

## Before the trial

### Facilitator and participant

- The facilitator prepares the stack, starts the timer, hands over the task and
  records the result. The facilitator does not use the app during the trial.
- The participant is a new user. They must not have developed GenAImage, must
  not have run a trial before, and must not have seen the Flann description.

### Setup: fresh Compose stack

Run these commands from the root of a checkout of the build under test. The
setup follows [Docker Compose](../compose.md). Each step is needed, so do not
skip one. The order matters: `.env` must be ready before the stack starts, and
the checkpoint and model are added once the containers exist.

1. Record the build commit and the time:

   ```sh
   git rev-parse HEAD
   date --iso-8601=seconds
   ```

2. Prepare `.env` before the stack starts. Set the accelerator: for an AMD GPU,
   `COMPOSE_FILE=compose.yaml:compose.rocm.yaml`, with `VIDEO_GID` and
   `RENDER_GID` (see [AMD ROCm](../compose.md#amd-rocm-rdna4)); for an NVIDIA
   GPU, `compose.nvidia.yaml`; for the CPU, leave `COMPOSE_FILE` unset. Set the
   text model, and set the vision model only if the trial uses one. Never leave
   a model setting empty.

   ```sh
   cp -n .env.example .env
   ```

   In `.env`, set `GENAIMAGE_LLM_TEXT_MODEL=qwen3:8b`.

3. Wipe all state, including models, outputs and run records, so the trial
   starts from nothing. This also removes any containers:

   ```sh
   docker compose down --volumes
   ```

4. Start the stack and wait until it is healthy:

   ```sh
   docker compose up -d --build --wait
   docker compose ps
   ```

5. Add the checkpoint. Download `sd_xl_base_1.0.safetensors` from
   `stabilityai/stable-diffusion-xl-base-1.0` on Hugging Face. Check it against
   the SHA-256 that Hugging Face shows for that file, then copy it in and confirm
   that ComfyUI lists it:

   ```sh
   sha256sum sd_xl_base_1.0.safetensors
   docker compose cp sd_xl_base_1.0.safetensors comfyui:/opt/comfyui/models/checkpoints/
   curl -s http://127.0.0.1:8188/object_info/CheckpointLoaderSimple
   ```

   The last command must list `sd_xl_base_1.0.safetensors`. If it does not, stop
   and record the failure.

6. Pull the text model through the GenAImage CLI, as [Docker Compose](../compose.md#adding-models)
   describes, then restart GenAImage so it reads `.env`:

   ```sh
   docker compose exec genaimage genaimage models pull qwen3:8b
   docker compose up -d --wait genaimage
   ```

7. Check the build and the stack before the participant starts:

   ```sh
   docker compose exec genaimage genaimage --version
   curl -s http://127.0.0.1:8190/api/v1/health
   curl -s http://127.0.0.1:8190/api/v1/workflows
   docker compose exec genaimage genaimage doctor
   ```

   The workflow list must include `character-portrait`. If the doctor reports
   any check that is not `ok`, record it in the results before the trial. Do not
   start the trial with an unexplained failure.

8. Record the hardware and models in the results row:

   - Hardware: CPU, RAM (`free -h`), GPU name and VRAM, OS and kernel
     (`uname -r`), and the accelerator named in `COMPOSE_FILE`.
   - Models: checkpoint file name, text model name, vision model name or
     `none`, and the ComfyUI and Ollama image tags from `docker compose images`.

### Hardware fit

The Flann task needs an image model that runs on the participant's GPU. If the
checkpoint does not load, the trial is void. Record the failure and stop.

## The task

The participant works in the chat, from the chat home at
`http://127.0.0.1:8190/#/`. Give them the description below, exactly as written,
and nothing else.

### The task description

Give the participant this text exactly as written. It is in English. A trial may give
it in the participant's language only if the protocol records the translation used
in the trial notes, and the translation is the only change.

```text
Painterly rough fantasy character-concept painting, full-body vertical 2:3 composition, of Flann (Red), a 17-year-old 170 cm street-raised rebel, slender and agile, with an expressive disproportionately broad brick-red patchwork gambeson, narrow waist and slim legs. Tousled dark-brown hair with irregular pointed red streaks, warm dark-brown eyes, handsome adolescent face and asymmetric mocking smile, red spherical earrings. Medieval-skater silhouette reinterpreted through salvaged clothing: dark skinny trousers, mismatched metal knee guards, low wide skate-sneaker-inspired boots, visible stitches, rivets and repairs, asymmetrical chainmail and metal plates. No helmet and no cape. Relaxed slightly off-balance stance ready to spring, holding an approximately two-metre handcrafted hafted maul with visibly assembled salvaged-metal shaft, compact stocky head, flat striking face and identifiable serrated side. Painterly concept-art finish with loose expressive brushwork, visible brush strokes, dry-brush marks, broken edges, rough colour blocking and strong value grouping. Detailed face and key character features; looser clothing and accessories; limited muted palette dominated by brick red, black, charcoal, dark brown and worn steel grey. Traditional gouache and oil-paint influence translated into digital painting. Semi-realistic, unfinished professional visual-development aesthetic, optimistic, confident and provocative rather than angry or gloomy. Avoid photorealism, smooth airbrush gradients, perfectly clean outlines, uniform high detail, glossy digital paint, polished final illustration, excessive ornaments, generic AI fantasy, uniform medieval armour, knight or noble-warrior styling, muscular barbarian proportions, military uniform, pristine chrome, symmetrical armour, dark desaturated villain mood, angry expression, extra weapons and busy background. Preserve a clear readable silhouette and show the whole character and the full maul.
```

### Rules for the participant

- Use the chat only, on the chat home. Do not open the Generate page, Workflows,
  Models, Settings or Setup.
- Describe the character in your own words, and give the description above as
  your starting point.
- Confirm each proposal yourself, or change it and confirm. Only you can
  approve a run.
- Ask the assistant anything you need. You may not ask the facilitator.

### What the facilitator may do

- Hand over the task and the rules above, and read them out if asked.
- Start the timer, and stop it when the rubric is met.
- Record every question the participant asks, every error message shown on
  screen and every stop.
- Restart the stack if it has stopped on its own. Record the restart and its
  time. Continue only if the trial is still valid.

### What the facilitator may not do

- Suggest a prompt, a workflow, a preset, a layout, a checkpoint, a seed, a
  setting, a model or a page.
- Explain what the app or the assistant does, or correct it.
- Confirm, edit or reject a proposal, or submit a run, for the participant.
- Say whether an image is recognisable, or count elements for the participant.
- Open a page for the participant, or type into the chat.
- Answer a question about the Flann character, or add to the description.

If a participant asks for help, answer "I can't help with that during the trial.
Please do what you think is best." Record the question.

## Timing

- **Start:** the moment the participant's browser first shows the portal at
  `http://127.0.0.1:8190`, and the facilitator starts a timer.
- **Stop:** the moment the participant says an image is recognisable under the
  rubric below. Write the elapsed time to the second, such as `07:42`.
- **Time limit (proposed; confirm with the product owner):** the trial ends 30 minutes after the start, even when no
  recognisable image has been found. The exit gate uses the 10-minute limit.
  Record a time of `not recognisable in 30 min` when the limit ends the trial.

The participant may keep working after the time to recognisable image is
recorded, until four images have been judged or the 30-minute limit applies.

## Recognisability rubric

An image is **recognisable** only when both conditions hold, and the
participant judges each one:

1. The participant confirms that the image shows their character.
2. At least **6 of the 10** mandatory elements below are visible in the image.
   An element counts as visible only if the participant can point to it. The
   facilitator does not count for them.

Judge each image separately. A pass on one image does not carry to the others.

### The 10 mandatory elements

These are the rubric items. Each is taken from the task description above. An
element is visible only if the participant can point to it in the image.

1. **Build:** slender and agile, 17 years old, 170 cm.
2. **Hair:** tousled dark-brown hair with irregular pointed red streaks.
3. **Eyes:** warm dark-brown eyes.
4. **Earrings:** red spherical earrings.
5. **Gambeson:** expressive, disproportionately broad brick-red patchwork gambeson.
6. **Trousers:** dark skinny trousers.
7. **Knee guards:** mismatched metal knee guards.
8. **Shoes:** low wide skate-sneaker-inspired boots.
9. **Chainmail:** asymmetrical chainmail and metal plates.
10. **Maul:** an approximately two-metre hafted maul with an identifiable serrated side.

### Context, not rubric items

These parts of the description are context for the facilitator. The rubric does
not score them, and the facilitator does not count them.

- **Palette:** limited and muted, dominated by brick red, black, charcoal, dark
  brown and worn steel grey.
- **Style:** painterly rough fantasy concept painting, full-body, vertical 2:3,
  with a clear readable silhouette.
- **Avoid:** photorealism, glossy or polished finish, symmetrical or pristine
  armour, uniform medieval armour, military uniform, angry or villain mood, and
  busy backgrounds, among the other items in the text.

### Images judged

The participant judges up to four images. The four are the images of one
confirmed batch of four. Record each image as `yes` or `no` for the character
and the element count (0 to 10). Record the result in the results table as
"recognisable out of 4". If fewer than four images are generated by the time
limit, record the count and write "not a batch of four" in the notes.

## Survey

Give the participant the form below after the last image is judged, and before
they see the results. The participant fills it in alone. Record the answers
exactly as given.

Copy this form into the trial notes:

```text
Participant: P_____    Date: __________    Build commit: __________

Overall satisfaction (0 = very dissatisfied, 10 = very satisfied): ___ / 10

Rate each statement from 1 (strongly disagree) to 5 (strongly agree):

1. Clarity: I knew what to do.                          ___ / 5
2. Trust: I believed what the app told me.              ___ / 5
3. Speed: the app was fast enough.                      ___ / 5
4. Image quality: the images were good enough.          ___ / 5
5. Would use again: I would use this again.             ___ / 5

Worst moment (free text):
__________________________________________________________

Best moment (free text):
__________________________________________________________
```

Record the free-text answers word for word. A blank answer is recorded as
`not recorded`.

## Exit gate

The exit gate in [#210](https://github.com/eemaldi/genaimage/issues/210) passes
when both conditions hold for one trial:

- At least **1 of 4** images is recognisable, and the time to the first
  recognisable image is **under 10 minutes**.
- The **overall satisfaction** score is **at least 7/10**.

A trial that does not meet both conditions fails the gate. A trial that was
void (for example, the checkpoint did not load) does not count, and the void
trial is recorded with its reason in [results.md](results.md).

## After the trial

1. Add one row to the table in [results.md](results.md). Use `not recorded`
   for anything that was not recorded. Never estimate a value.
2. Store the trial notes, timings, survey form and images in the trial folder on
   the trial machine. Do not upload them.
3. Record any new finding as a follow-up issue, with the finding and its evidence.
