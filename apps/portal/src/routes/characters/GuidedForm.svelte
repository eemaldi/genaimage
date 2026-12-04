<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import {
    api,
    ApiProblemError,
    formatExactJson,
    supportsExactNumberWrites,
    BindingFloat,
    type SubmitRunRequest,
  } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import Input from '../../lib/ui/Input.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Select from '../../lib/ui/Select.svelte';
  import ImageField from '../generate/ImageField.svelte';
  import ParameterField from '../generate/ParameterField.svelte';
  import {
    bindingError,
    initialField,
    isNegativePromptParameter,
    isPromptParameter,
    randomSeed,
    type FieldState,
    type Scalar,
    type Workflow,
  } from '../generate/model';
  import {
    buildRunBody,
    findTemplate,
    layoutOptions,
    matchingProfiles,
    promptVariables,
    seedSource,
    sourceLabel,
    tidyPrompt,
    variationSourceFromReview,
    type EffectiveValue,
    type Template,
    type VariationSource,
    type WorkflowSummary,
  } from './guided';
  import InheritedList from './InheritedList.svelte';
  import { clearPending, loadPending, savePending } from './storage';
  import { toProblem, isDefinitive } from './problem';
  import { advancedSummary, showAdvanced } from '../../lib/ui/advanced';
  import AdvancedToggle from '../../lib/ui/AdvancedToggle.svelte';
  import { viewLabel, type View } from './spec';

  type SpecVersion = components['schemas']['SpecVersionResponse'];
  type Reference = components['schemas']['ReferenceResponse'];
  type Run = components['schemas']['RunResponse'];
  type Inherited = components['schemas']['WorkflowInheritedInput'];
  type Review = {
    inputsKey: string;
    body: Readonly<SubmitRunRequest>;
    key: string;
    effective: EffectiveValue[];
    inherited: Inherited[];
    ignored: string[];
    preset: string;
    workflow: Workflow;
    /** Values the browser drew or built, by their real origin, until the user edits them. */
    origins: Record<string, string>;
    accepted?: string;
  };

  let {
    characterId,
    specVersion,
    workflows,
    templates,
    checkpoints,
    references,
    onRun,
    onVariations,
  }: {
    characterId: string;
    specVersion: SpecVersion;
    workflows: WorkflowSummary[];
    templates: Template[];
    checkpoints: components['schemas']['CheckpointsResponse'];
    references: Reference[];
    onRun: (run: Run) => void;
    onVariations: (source: VariationSource) => void;
  } = $props();

  const uid = $props.id();
  const spec = $derived(specVersion.spec);
  let workflowId = $state(untrack(() => workflows[0]?.id ?? ''));
  let workflow = $state.raw<Workflow>();
  let workflowProblem = $state<Problem>();
  let preset = $state('');
  let checkpoint = $state('');
  let view = $state<View | ''>(
    untrack(() => specVersion.spec.views?.[0] ?? ''),
  );
  let prompt = $state('');
  let lastBuilt = $state('');
  let promptEdited = $derived(prompt !== lastBuilt);
  let promptProblem = $state<Problem>();
  let promptNote = $state('');
  let images = $state<Record<string, string>>({});
  const advanced = new SvelteMap<string, FieldState>();
  let errors = $state.raw<Record<string, string>>({});
  let advancedOpen = $state($showAdvanced);
  $effect(() => {
    if ($showAdvanced) advancedOpen = true;
  });
  let review = $state.raw<Review>();
  let validating = $state(false);
  let reviewProblem = $state<Problem>();
  let submitting = $state(false);
  let submitProblem = $state<Problem>();
  let status = $state('');
  let reviewHeading = $state<HTMLElement>();
  // An unsettled submission: nothing else may be sent until it is retried or discarded.
  let restored = $state.raw<
    { key: string; body: SubmitRunRequest } | undefined
  >(
    loadPending<SubmitRunRequest>(
      untrack(() => characterId),
      'run',
    ),
  );
  let builtOrigin = $state('');
  let uploadMessage = $state('');

  let layouts = $derived(workflow ? layoutOptions(workflow) : []);
  let profiles = $derived(
    workflow ? matchingProfiles(workflow, checkpoint) : [],
  );
  // Offer a lone exact match, but never pick between several.
  let profileChoice = $derived(profiles.length === 1 ? profiles[0].id : '');
  let profile = $derived(profiles.find(({ id }) => id === profileChoice));
  let imageParameters = $derived(
    Object.entries(workflow?.parameters ?? {}).filter(
      ([, parameter]) => parameter.kind === 'image_upload',
    ),
  );
  let promptName = $derived(
    Object.entries(workflow?.parameters ?? {}).find(
      ([name, parameter]) =>
        isPromptParameter(name, parameter) &&
        !isNegativePromptParameter(name, parameter),
    )?.[0],
  );
  let advancedNames = $derived(
    Object.entries(workflow?.parameters ?? {})
      .filter(
        ([name, parameter]) =>
          name !== workflow?.checkpoint_parameter &&
          name !== promptName &&
          parameter.kind !== 'image_upload' &&
          !(layouts.length && ['width', 'height'].includes(name)),
      )
      .map(([name]) => name),
  );
  let activeReferences = $derived(
    references.filter((item) => !item.removed_at),
  );
  let inputsKey = $derived(
    JSON.stringify([
      workflow?.revision,
      specVersion.version,
      preset,
      checkpoint,
      profile?.revision ?? null,
      prompt,
      images,
      [...advanced].map(([name, field]) => [
        name,
        field.source,
        field.seedMode,
        field.draft ?? formatText(field.value),
      ]),
    ]),
  );
  let current = $derived(review?.inputsKey === inputsKey ? review : undefined);

  function formatText(value: Scalar | undefined): string {
    return value === undefined ? '' : formatExactJson(value, 0);
  }

  $effect(() => {
    const id = workflowId;
    if (!id) return;
    const controller = new AbortController();
    workflow = undefined;
    workflowProblem = undefined;
    review = undefined;
    api
      .getWorkflow(id, { signal: controller.signal, exactBindings: true })
      .then((loaded) => {
        if (controller.signal.aborted) return;
        advanced.clear();
        for (const [name, parameter] of Object.entries(loaded.parameters))
          advanced.set(name, initialField(parameter));
        const options = layoutOptions(loaded);
        preset = options[0]?.value ?? '';
        images = {};
        checkpoint = '';
        workflow = loaded;
      })
      .catch((failure: unknown) => {
        if (!controller.signal.aborted)
          workflowProblem = toProblem(failure, 'Could not load the workflow');
      });
    return () => controller.abort();
  });

  let renderRun = 0;
  async function rebuildPrompt() {
    const template = findTemplate(templates, workflowId);
    if (!template) {
      promptNote =
        'The pack prompt template is not installed, so write the prompt yourself.';
      return;
    }
    const mine = ++renderRun;
    promptProblem = undefined;
    try {
      const result = await api.renderTemplate({
        ref: template.ref,
        sha256: template.sha256,
        variables: promptVariables(spec, view, template),
      });
      if (mine !== renderRun) return;
      prompt = lastBuilt = tidyPrompt(result.text);
      builtOrigin = `Built from spec version ${specVersion.version} with the “${template.title}” template`;
      promptNote = `${builtOrigin}.`;
    } catch (failure) {
      if (mine === renderRun)
        promptProblem = toProblem(failure, 'Could not build the prompt');
    }
  }
  $effect(() => {
    void [workflowId, spec, view, templates];
    if (!untrack(() => promptEdited)) void untrack(rebuildPrompt);
  });

  function advancedField(name: string): FieldState {
    return advanced.get(name) ?? initialField(workflow!.parameters[name]);
  }

  function collect(): {
    parameters: Record<string, Scalar>;
    found: Record<string, string>;
    origins: Record<string, string>;
  } {
    const found: Record<string, string> = {};
    const origins: Record<string, string> = {};
    const parameters: Record<string, Scalar> = {};
    const wf = workflow!;
    if (wf.checkpoint_parameter) {
      if (checkpoint) parameters[wf.checkpoint_parameter] = checkpoint;
      else found.checkpoint = 'Choose an installed checkpoint.';
    }
    if (promptName) {
      if (prompt.trim()) {
        parameters[promptName] = prompt;
        if (!promptEdited && builtOrigin) origins[promptName] = builtOrigin;
      } else found.prompt = 'Write or rebuild the prompt.';
    }
    for (const [name] of imageParameters) {
      if (images[name]) parameters[name] = images[name];
      else found[`image:${name}`] = 'Choose an image for this input.';
    }
    for (const name of advancedNames) {
      const parameter = wf.parameters[name];
      const field = advancedField(name);
      const edited = field.source === 'user' || field.seedMode === 'random';
      if (parameter.kind === 'seed') {
        if (field.seedMode !== 'random' && edited) {
          const error = bindingError(parameter, field);
          if (error) found[name] = error;
          else if (field.value !== undefined) parameters[name] = field.value;
        } else {
          try {
            const seed = randomSeed(parameter);
            if (seed === undefined) found[name] = 'No valid seed is available.';
            else {
              parameters[name] = seed;
              origins[name] = seedSource;
            }
          } catch (failure) {
            found[name] =
              failure instanceof Error
                ? failure.message
                : 'No seed is available.';
          }
        }
      } else if (edited) {
        const error = bindingError(parameter, field);
        if (error) found[name] = error;
        else if (field.value !== undefined) parameters[name] = field.value;
      }
    }
    for (const [name, value] of Object.entries(parameters))
      if (
        (typeof value === 'bigint' || value instanceof BindingFloat) &&
        !supportsExactNumberWrites()
      )
        found[name] =
          'Update your browser to send this number without changing it.';
    return { parameters, found, origins };
  }

  async function requestReview(event: SubmitEvent) {
    event.preventDefault();
    if (!workflow || validating || restored || submitting) return;
    review = undefined;
    reviewProblem = undefined;
    status = '';
    const wf = workflow;
    const { parameters, found, origins } = collect();
    errors = found;
    if (advancedNames.some((name) => name in found)) advancedOpen = true;
    if (Object.keys(found).length) {
      status = 'Fix the highlighted fields, then review again.';
      return;
    }
    const body = buildRunBody({
      workflow: wf,
      preset,
      parameters,
      profile,
      characterId,
      specVersion: specVersion.version,
    });
    validating = true;
    try {
      const result = await api.validateWorkflow(
        wf.id,
        {
          parameters: body.parameters,
          workflow_revision: wf.revision,
          preset: preset || undefined,
          checkpoint_profile: body.checkpoint_profile,
          checkpoint_profile_revision: body.checkpoint_profile_revision,
        },
        { exactResponse: true },
      );
      if (result.revision !== wf.revision) {
        reviewProblem = {
          title: 'The workflow changed during validation',
          recovery: 'Reload the page and review it again.',
        };
        return;
      }
      if (profile && result.checkpoint_profile_revision !== profile.revision) {
        reviewProblem = {
          title: 'The checkpoint profile changed during validation',
          recovery: 'Reload the page and review it again.',
        };
        return;
      }
      const problems = result.parameter_errors.map(({ parameter, reason }) => ({
        key: parameter,
        reason,
      }));
      if (
        !result.valid ||
        problems.length ||
        result.node_check.status !== 'available'
      ) {
        reviewProblem = {
          title: 'The workflow did not pass server validation',
          detail:
            result.node_check.status === 'missing'
              ? `Missing backend nodes: ${result.node_check.missing_classes.join(', ')}.`
              : (result.node_check.reason ?? undefined),
          recovery: 'Correct the errors and review again.',
          errors: problems,
        };
        return;
      }
      review = {
        inputsKey,
        body,
        key: crypto.randomUUID(),
        effective: result.effective_values ?? [],
        inherited: result.inherited_inputs ?? [],
        ignored: result.ignored_profile_values ?? [],
        preset,
        workflow: wf,
        origins,
      };
      await tick();
      reviewHeading?.focus();
    } catch (failure) {
      reviewProblem = toProblem(failure, 'Could not validate the request');
    } finally {
      validating = false;
    }
  }

  async function send(body: SubmitRunRequest, key: string) {
    // Never overwrite an unsettled slot with a different request.
    if (restored && restored.key !== key) return;
    submitting = true;
    submitProblem = undefined;
    restored = { key, body };
    savePending(characterId, 'run', { key, body });
    try {
      const run = await api.createRun(body, key);
      clearPending(characterId, 'run');
      restored = undefined;
      if (review?.key === key) review = { ...review, accepted: run.id };
      status = `Run ${run.id} was accepted as ${run.status}. Images appear below only once ComfyUI confirms them.`;
      onRun(run);
    } catch (failure) {
      if (isDefinitive(failure)) {
        clearPending(characterId, 'run');
        restored = undefined;
      }
      submitProblem =
        failure instanceof ApiProblemError &&
        failure.type === 'urn:genaimage:problem:workflow-changed'
          ? {
              ...failure.problem,
              recovery:
                'Nothing was submitted. Reload the page and review the changed workflow again.',
            }
          : toProblem(failure, 'Could not submit the run');
    } finally {
      submitting = false;
    }
  }

  function submit() {
    const active = current;
    if (!active || active.accepted || submitting || restored) return;
    void send(active.body, active.key);
  }

  function retryRestored() {
    if (restored && !submitting) void send(restored.body, restored.key);
  }
  function discardRestored() {
    clearPending(characterId, 'run');
    restored = undefined;
  }

  function startVariations() {
    const active = current;
    if (!active) return;
    const source = variationSourceFromReview(
      active.workflow,
      active.preset,
      active.effective,
      `Reviewed request for spec version ${specVersion.version}`,
      {
        profileRevision: active.body.checkpoint_profile_revision,
        profileId: active.body.checkpoint_profile,
        origins: active.origins,
        character: active.body.character
          ? {
              id: active.body.character.id,
              specVersion: active.body.character.spec_version,
            }
          : undefined,
      },
    );
    if (!source) {
      reviewProblem = {
        title: 'This workflow has no seed to vary',
        recovery: 'Choose a workflow with a seed parameter.',
      };
      return;
    }
    onVariations(source);
  }

  const display = (value: unknown) =>
    typeof value === 'string' ? value : formatExactJson(value, 0);
  const referenceLabel = (item: Reference) =>
    `${item.role}: ${item.note || item.upload_id.slice(0, 19)}`;
</script>

<section aria-labelledby="guided-heading">
  <h3 id="guided-heading">Concept art request</h3>
  <p>
    Uses spec version {specVersion.version}. Every choice below is shown again,
    with its source, before anything is submitted.
  </p>

  {#if restored}
    <section class="notice" aria-labelledby="restored-heading">
      <h3 id="restored-heading">
        {submitting ? 'Submitting' : 'A submission did not finish'}
      </h3>
      <p>
        A run for workflow <code>{restored.body.workflow}</code>
        {submitting ? 'is being sent' : 'was sent but its outcome is unknown'}.
        Until it is settled, nothing else can be reviewed or sent. Retrying
        sends the same request with the same Idempotency-Key, so it can never
        create a second run. Check <a href="#/jobs">Jobs</a> first if you prefer.
      </p>
      <div class="actions">
        <Button onclick={retryRestored} disabled={submitting}
          >Retry the same request</Button
        >
        <Button onclick={discardRestored} disabled={submitting}
          >Discard it</Button
        >
      </div>
    </section>
  {/if}

  <form novalidate onsubmit={requestReview}>
    <Select
      label="Workflow"
      bind:value={workflowId}
      options={workflows.map(({ id, name }) => ({ value: id, label: name }))}
      hint={workflows.find(({ id }) => id === workflowId)?.description ??
        undefined}
    />
    {#if workflowProblem}<ProblemDetails problem={workflowProblem} />{/if}
    {#if !workflow && !workflowProblem}<p role="status">Loading workflow…</p>
    {:else if workflow}
      {#if workflow.checkpoint_parameter}
        <Select
          label="Checkpoint"
          bind:value={checkpoint}
          error={errors.checkpoint}
          options={[
            { value: '', label: 'Choose an installed checkpoint' },
            ...checkpoints.checkpoints.map((name) => ({
              value: name,
              label: name,
            })),
          ]}
          hint={checkpoints.checkpoints.length
            ? checkpoints.refresh_note
            : 'ComfyUI reports no checkpoints. Add one and refresh ComfyUI.'}
        />
        {#if checkpoint}
          <div class="profile" aria-live="polite">
            {#if profiles.length}
              <Select
                label="Checkpoint profile"
                bind:value={profileChoice}
                options={[
                  { value: '', label: 'No profile' },
                  ...profiles.map(({ id, label }) => ({ value: id, label })),
                ]}
                hint="Suggested because it lists this exact checkpoint."
              />
              {#if profile}
                <details>
                  <summary>What “{profile.label}” sets</summary>
                  {#if profile.note}<p>{profile.note}</p>{/if}
                  <p>
                    Sets {Object.entries(profile.values)
                      .map(([key, value]) => `${key} ${display(value)}`)
                      .join(', ')}. You can still change these under Advanced.
                  </p>
                  {#if profile.ignored?.length}<p>
                      Not defined by this workflow, so not applied: {profile.ignored.join(
                        ', ',
                      )}.
                    </p>{/if}
                </details>
              {/if}
            {:else}
              <p>
                No profile for this checkpoint. The workflow’s own defaults
                apply; none is guessed from the file name.
              </p>
            {/if}
          </div>
        {/if}
      {/if}

      {#each imageParameters as [name, parameter] (name)}
        <fieldset>
          <legend>Image input: {name}</legend>
          {#if parameter.description}<p>{parameter.description}</p>{/if}
          <p>You choose every image; the assistant never does.</p>
          <Select
            label={`Reference for ${name}`}
            error={errors[`image:${name}`]}
            bind:value={
              () =>
                activeReferences.some((item) => item.upload_id === images[name])
                  ? images[name]
                  : '',
              (id) => {
                images[name] = id;
              }
            }
            options={[
              {
                value: '',
                label: activeReferences.length
                  ? 'Choose a reference'
                  : 'No references attached',
              },
              ...activeReferences.map((item) => ({
                value: item.upload_id,
                label: referenceLabel(item),
              })),
            ]}
          />
          <ImageField
            id={`${uid}-image-${name}`}
            label={`Or upload another image for ${name}`}
            required={false}
            value={images[name]}
            change={(id) => (images[name] = id)}
            status={(message) => (uploadMessage = message ?? '')}
          />
        </fieldset>
      {/each}
      {#if uploadMessage}<p role="status">{uploadMessage}</p>{/if}

      <div class="prompt">
        <Input
          label="Prompt"
          bind:value={prompt}
          multiline
          rows={5}
          error={errors.prompt}
          hint={promptEdited
            ? 'Edited by you. Changes to the spec do not replace it.'
            : promptNote}
        />
        <Button onclick={rebuildPrompt}
          >Rebuild the prompt from spec version {specVersion.version}</Button
        >
        {#if promptProblem}<ProblemDetails problem={promptProblem} />{/if}
      </div>

      {#if layouts.length || (spec.views?.length && workflowId !== 'character-turnaround')}
        <details>
          <summary
            >Layout and view{preset || view
              ? ` (${[
                  preset &&
                    (layouts.find(({ value }) => value === preset)?.label ??
                      preset),
                  view && viewLabel(view),
                ]
                  .filter(Boolean)
                  .join(', ')})`
              : ''}</summary
          >
          {#if layouts.length}
            <Select
              label="Layout"
              bind:value={preset}
              options={layouts.map(({ value, label }) => ({ value, label }))}
              hint={layouts.find(({ value }) => value === preset)?.description}
            />
          {/if}

          {#if spec.views?.length && workflowId !== 'character-turnaround'}
            <Select
              label="View"
              bind:value={view}
              options={[
                { value: '', label: 'Template default' },
                ...spec.views.map((value) => ({
                  value,
                  label: viewLabel(value),
                })),
              ]}
            />
          {/if}
        </details>
      {/if}

      <AdvancedToggle />
      <details bind:open={advancedOpen}>
        <summary
          >{advancedSummary(
            'Advanced settings',
            advancedNames.length,
            $showAdvanced,
          )}</summary
        >
        <p>
          These stay at the workflow’s defaults unless you change them. The seed
          is random for each review unless you lock one.
        </p>
        {#each advancedNames as name (name)}
          <ParameterField
            id={`${uid}-adv-${name}`}
            sharedDefault={false}
            {name}
            parameter={workflow.parameters[name]}
            field={advancedField(name)}
            error={errors[name]}
            update={(next) => advanced.set(name, next)}
            reset={() =>
              advanced.set(name, initialField(workflow!.parameters[name]))}
            uploadStatus={() => undefined}
            workflowId={workflow.id}
            positivePrompt={prompt}
          />
        {/each}
      </details>

      <Button
        type="submit"
        variant="primary"
        disabled={validating || !!restored}
        >{validating ? 'Checking…' : 'Review what will be submitted'}</Button
      >
    {/if}
  </form>
  <p role="status">{status}</p>
  {#if reviewProblem}<ProblemDetails problem={reviewProblem} />{/if}
  {#if submitProblem}<ProblemDetails problem={submitProblem} />{/if}

  {#if current}
    <section class="review" aria-labelledby="review-heading">
      <h3 id="review-heading" tabindex="-1" bind:this={reviewHeading}>
        Review before submitting
      </h3>
      <dl class="facts">
        <dt>Character</dt>
        <dd><code>{characterId}</code>, spec version {specVersion.version}</dd>
        <dt>Workflow</dt>
        <dd>
          {current.workflow.title} (<code>{current.workflow.id}</code>), pinned
          to revision <code>{current.workflow.revision}</code>
        </dd>
        <dt>Checkpoint profile</dt>
        <dd>
          {current.body.checkpoint_profile
            ? `${current.body.checkpoint_profile}, revision ${current.body.checkpoint_profile_revision}`
            : 'None'}
        </dd>
        <dt>Layout</dt>
        <dd>
          {current.preset
            ? (current.workflow.preset_info?.[current.preset]?.label ??
              current.preset)
            : 'None'}
        </dd>
      </dl>
      <table>
        <caption>Every value this run will use</caption>
        <thead>
          <tr
            ><th scope="col">Parameter</th><th scope="col">Value</th><th
              scope="col">Source</th
            ></tr
          >
        </thead>
        <tbody>
          {#each current.effective as value (value.parameter)}
            <tr>
              <th scope="row">{value.parameter}</th>
              <td class="value">{display(value.value)}</td>
              <td
                >{sourceLabel(value, current.workflow, current.preset, {
                  origin: current.origins[value.parameter],
                  profileRevision: current.body.checkpoint_profile_revision,
                })}</td
              >
            </tr>
          {/each}
        </tbody>
      </table>
      {#if current.ignored.length}<p>
          Profile values this workflow does not define, so not applied: {current.ignored.join(
            ', ',
          )}.
        </p>{/if}
      <InheritedList items={current.inherited} />
      <div class="actions">
        <Button
          variant="primary"
          onclick={submit}
          disabled={submitting || !!restored || !!current.accepted}
          >{current.accepted ? 'Submitted' : 'Generate one image'}</Button
        >
        <Button onclick={startVariations}>Make variations of this</Button>
      </div>
    </section>
  {/if}
</section>

<style>
  form {
    display: grid;
    gap: var(--space-3);
    max-width: 44rem;
    justify-items: start;
  }
  form :global(.ui-field) {
    width: 100%;
  }
  fieldset,
  .profile,
  .notice,
  .review {
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    padding: var(--space-3);
    width: 100%;
    background: var(--surface);
  }
  .profile p {
    margin: var(--space-1) 0 0;
  }
  .review {
    margin-block-start: var(--space-4);
    max-width: 52rem;
  }
  .facts {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--space-1) var(--space-3);
  }
  .facts dd {
    margin: 0;
  }
  table {
    border-collapse: collapse;
    width: 100%;
  }
  th,
  td {
    text-align: start;
    vertical-align: top;
    padding: var(--space-1) var(--space-2);
    border-block-end: 1px solid var(--border);
  }
  tbody th {
    white-space: nowrap;
  }
  td:last-child {
    min-width: 11rem;
  }
  .value {
    font-family: var(--font-code);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    align-items: end;
    margin-block-start: var(--space-3);
  }
  .prompt {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
    width: 100%;
  }
</style>
