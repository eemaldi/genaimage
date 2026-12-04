<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import {
    api,
    ApiProblemError,
    formatExactJson,
    parseAssistantJson,
    type AssistantStream,
  } from '../api/client';
  import Button from '../ui/Button.svelte';
  import Dialog from '../ui/Dialog.svelte';
  import ProblemDetails, { type Problem } from '../ui/ProblemDetails.svelte';
  import {
    asCancelPreview,
    asRecord,
    asRerunPreview,
    asRunProposal,
    asVariationsPreview,
    asVariationsResult,
    CANCELLATION_REQUESTED,
    characterIsOutdated,
    compactPreview,
    compactSuccess,
    generateAction,
    invocationOutcome,
    isCompactTool,
    runPins,
    sourceLabel,
    toolCopy,
    type ModelCheck,
    type RunPins,
    confirmationStatusBadge,
  } from './card-utils';
  import type { Confirmation } from './model';
  import StatusBadge from '../ui/StatusBadge.svelte';
  import UploadValue from './UploadValue.svelte';

  let {
    confirmation,
    conversationId,
    onstream,
  }: {
    confirmation: Confirmation;
    conversationId: string;
    onstream?: (stream: AssistantStream) => Promise<void>;
  } = $props();

  type SchemaField = {
    name: string;
    required: boolean;
    type: 'string' | 'number' | 'integer' | 'boolean' | 'object' | 'array';
  };

  const uid = $props.id();
  const initialConfirmation = untrack(() => confirmation);
  const fallbackSchema = {
    type: 'object',
    required: ['workflow_id', 'workflow_revision', 'parameters'],
    properties: {
      workflow_id: { type: 'string' },
      workflow_revision: { type: 'string' },
      preset: { type: 'string' },
      parameters: { type: 'object' },
    },
  };
  const controller = new AbortController();
  let status = $state(initialConfirmation.status);
  let preview = $state<unknown>(initialConfirmation.preview);
  let previewToken = $state(initialConfirmation.preview_token);
  let invocationResult = $state<unknown>(initialConfirmation.invocation_result);
  let invocationError = $state(
    initialConfirmation.invocation_error ??
      initialConfirmation.validation_error ??
      '',
  );
  let busy = $state(false);
  let problem = $state<Problem>();
  let workflowChanged = $state(false);
  let editOpen = $state(false);
  let rejectOpen = $state(false);
  let rejectReason = $state('');
  let editorText = $state('');
  let editorFallback = $state(false);
  let fieldDrafts = $state<Record<string, string>>({});
  let editorProblem = $state<Problem>();
  let editorBusy = $state(false);
  let editPreview = $state<unknown>();
  let editPreviewToken = $state('');
  let reviewedArguments = $state<unknown>();
  let reviewedFingerprint = $state('');
  let previewStale = $state(false);
  let announcement = $state('');

  const copy = $derived(toolCopy(confirmation.tool, confirmation.arguments));
  const compact = $derived(isCompactTool(confirmation.tool));
  const compactTier = $derived(confirmation.tier === 'compact');
  const compactView = $derived(
    compact && preview !== undefined
      ? compactPreview(confirmation.tool, preview)
      : undefined,
  );
  const written = $derived(
    compact
      ? compactSuccess(confirmation.tool, invocationResult, preview)
      : undefined,
  );
  const writtenUpload = $derived(
    confirmation.tool === 'attach_reference'
      ? asRecord(invocationResult)?.upload_id
      : undefined,
  );
  const isCancel = $derived(confirmation.tool === 'cancel_run');
  const cancel = $derived(isCancel ? asCancelPreview(preview) : undefined);
  const isVariations = $derived(confirmation.tool === 'submit_variations');
  const variations = $derived(
    isVariations ? asVariationsPreview(preview) : undefined,
  );
  const batch = $derived(
    isVariations ? asVariationsResult(invocationResult) : undefined,
  );
  const rerun = $derived(
    confirmation.tool === 'rerun_with_changes'
      ? asRerunPreview(preview)
      : undefined,
  );
  const proposal = $derived(
    isCancel || compact ? undefined : asRunProposal(preview),
  );
  const pins = $derived(runPins(preview));
  const outcome = $derived(invocationOutcome(invocationResult));
  const generated = $derived(proposal ? generateAction(proposal) : undefined);
  const issues = $derived.by(() => {
    const record = asRecord(preview);
    return Array.isArray(record?.issues) ? record.issues : [];
  });
  const pending = $derived(status === 'pending');
  const schema = $derived(
    asRecord(confirmation.json_schema) ??
      (confirmation.tool === 'submit_run' ? fallbackSchema : undefined),
  );
  const schemaFields = $derived.by(() => {
    const properties = asRecord(schema?.properties);
    if (!properties || schema?.type !== 'object') return [] as SchemaField[];
    const required = Array.isArray(schema.required)
      ? new Set(
          schema.required.filter(
            (item): item is string => typeof item === 'string',
          ),
        )
      : new Set<string>();
    return Object.entries(properties).flatMap(([name, definition]) => {
      const record = asRecord(definition);
      const type = record?.type;
      return [
        'string',
        'number',
        'integer',
        'boolean',
        'object',
        'array',
      ].includes(String(type))
        ? [
            {
              name,
              required: required.has(name),
              type: type as SchemaField['type'],
            },
          ]
        : [];
    });
  });
  const runId = $derived(outcome.runId);
  const editFingerprint = $derived.by(() => {
    try {
      return formatExactJson(composeArguments(), 0);
    } catch {
      return '';
    }
  });
  const editReady = $derived(
    !!editPreviewToken &&
      !!reviewedFingerprint &&
      editFingerprint === reviewedFingerprint,
  );

  onMount(() => {
    if (pending && (!previewToken || preview === undefined))
      void refreshPersistedPreview();
  });
  onDestroy(() => controller.abort());

  $effect(() => {
    if (!editOpen) return;
    void tick().then(() =>
      document
        .getElementById(
          `${uid}-editor${editorFallback ? '-json' : `-${schemaFields[0]?.name}`}`,
        )
        ?.focus(),
    );
  });

  function asProblem(error: unknown, title: string): Problem {
    if (error instanceof ApiProblemError) return error.problem;
    return {
      title,
      detail: error instanceof Error ? error.message : undefined,
      recovery: 'Check the local GenAImage server and try again.',
    };
  }

  function displayIssue(issue: unknown) {
    try {
      return typeof issue === 'string' ? issue : formatExactJson(issue);
    } catch {
      return String(issue);
    }
  }

  function applyReplacement(failure: Problem) {
    if (failure.preview !== undefined) {
      preview = failure.preview;
      previewToken = failure.preview_token ?? '';
      workflowChanged = true;
      announcement =
        'The workflow changed. Review the replacement preview and confirm it explicitly.';
    }
  }

  async function refreshPersistedPreview() {
    busy = true;
    try {
      const response = await api.previewAssistantConfirmation(
        conversationId,
        initialConfirmation.confirmation_id,
        { arguments: initialConfirmation.arguments },
        { signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      preview = response.preview;
      previewToken = response.preview_token;
      problem = undefined;
    } catch (error) {
      if (controller.signal.aborted) return;
      problem = asProblem(error, 'Could not restore the confirmation preview');
      applyReplacement(problem);
    } finally {
      busy = false;
    }
  }

  function openEditor() {
    editorText = formatExactJson(confirmation.arguments);
    fieldDrafts = {};
    editPreview = undefined;
    editPreviewToken = '';
    reviewedArguments = undefined;
    reviewedFingerprint = '';
    previewStale = false;
    editorProblem = undefined;
    editorFallback = schemaFields.length === 0;
    editOpen = true;
  }

  function fieldValue(name: string) {
    if (Object.hasOwn(fieldDrafts, name)) return fieldDrafts[name];
    const argumentsRecord = asRecord(confirmation.arguments);
    const value = argumentsRecord?.[name];
    if (value === undefined) return '';
    return typeof value === 'string' || typeof value === 'boolean'
      ? String(value)
      : formatExactJson(value, 0);
  }

  function updateField(name: string, value: string) {
    fieldDrafts = { ...fieldDrafts, [name]: value };
    invalidateEditPreview();
  }

  function updateJson(value: string) {
    editorText = value;
    invalidateEditPreview();
  }

  function invalidateEditPreview() {
    previewStale = !!reviewedFingerprint;
    editPreviewToken = '';
    reviewedArguments = undefined;
    editPreview = undefined;
    editorProblem = undefined;
  }

  function composeArguments(): unknown {
    if (editorFallback) return parseAssistantJson(editorText);
    const original = parseAssistantJson(editorText);
    const record = asRecord(original);
    if (!record) throw new Error('Arguments must be a JSON object.');
    const values: Record<string, unknown> = { ...record };
    for (const field of schemaFields) {
      if (!Object.hasOwn(fieldDrafts, field.name)) continue;
      const draft = fieldDrafts[field.name];
      if (field.type === 'string') {
        if (!draft && !field.required) delete values[field.name];
        else values[field.name] = draft;
      } else if (!draft) {
        if (field.required) throw new Error(`${field.name} is required.`);
        delete values[field.name];
      } else {
        const parsed = parseAssistantJson(draft);
        if (field.type === 'boolean' && typeof parsed !== 'boolean')
          throw new Error(`${field.name} must be true or false.`);
        values[field.name] = parsed;
      }
    }
    return values;
  }

  function showJsonEditor() {
    try {
      editorText = formatExactJson(composeArguments());
      fieldDrafts = {};
      editorFallback = true;
      invalidateEditPreview();
      void tick().then(() =>
        document.getElementById(`${uid}-editor-json`)?.focus(),
      );
    } catch (error) {
      editorProblem = {
        title: 'Could not open the JSON editor',
        detail: error instanceof Error ? error.message : undefined,
        recovery: 'Correct the highlighted field value and try again.',
      };
    }
  }

  async function previewEdit() {
    if (editorBusy || status !== 'pending') return;
    editorBusy = true;
    editorProblem = undefined;
    try {
      const argumentsValue = composeArguments();
      const fingerprint = formatExactJson(argumentsValue, 0);
      const response = await api.previewAssistantConfirmation(
        conversationId,
        initialConfirmation.confirmation_id,
        { arguments: argumentsValue },
        { signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      editPreview = response.preview;
      editPreviewToken = response.preview_token;
      reviewedArguments = argumentsValue;
      reviewedFingerprint = fingerprint;
      previewStale = false;
      announcement =
        'Edited arguments previewed. Review every effective value.';
    } catch (error) {
      if (controller.signal.aborted) return;
      editPreviewToken = '';
      reviewedArguments = undefined;
      editorProblem = asProblem(
        error,
        'Could not preview the edited arguments',
      );
      if (
        error instanceof ApiProblemError &&
        (error.status === 409 || error.status === 422)
      )
        applyReplacement(editorProblem);
    } finally {
      editorBusy = false;
    }
  }

  async function consume(stream: AssistantStream) {
    if (onstream) return onstream(stream);
    for await (const frame of stream) {
      if (frame.event === 'tool_result' && 'tool_call_id' in frame.data) {
        const data = frame.data as {
          tool_call_id: string;
          ok: boolean;
          result?: unknown;
          error?: string;
        };
        if (data.tool_call_id !== confirmation.tool_call_id) continue;
        invocationResult = data.result;
        invocationError = data.error ?? '';
      } else if (frame.event === 'error' && 'error' in frame.data) {
        invocationError = String(
          frame.data.error ?? 'The tool invocation failed.',
        );
      }
    }
  }

  async function syncPersistedState() {
    try {
      const audit = await api.listAssistantToolCalls(conversationId, 200, {
        signal: controller.signal,
      });
      const record = audit.tool_calls.find(
        ({ confirmation_id }) =>
          confirmation_id === confirmation.confirmation_id,
      );
      if (!record?.confirmation_status) return;
      const next = record.confirmation_status;
      if (
        [
          'pending',
          'invoking',
          'succeeded',
          'failed',
          'rejected',
          'outcome_unknown',
          'expired',
        ].includes(next)
      )
        status = next as typeof status;
      invocationResult = record.invocation_result;
      invocationError =
        record.invocation_error ?? record.validation_error ?? '';
    } catch {
      // The in-memory invoking state remains conservative until the next load.
    }
  }

  async function decide(body: {
    decision: 'confirm' | 'edit' | 'reject';
    preview_token?: string;
    arguments?: unknown;
    reason?: string;
  }) {
    if (busy || !pending) return;
    busy = true;
    problem = undefined;
    workflowChanged = false;
    try {
      const stream = await api.decideAssistantConfirmation(
        conversationId,
        initialConfirmation.confirmation_id,
        body,
        { signal: controller.signal },
      );
      status = 'invoking';
      announcement = body.decision === 'reject' ? 'Dismissing…' : copy.busy;
      await consume(stream);
      await syncPersistedState();
      editOpen = false;
      rejectOpen = false;
      const finalStatus = String(status) as Confirmation['status'];
      announcement =
        finalStatus === 'succeeded'
          ? isCancel
            ? CANCELLATION_REQUESTED
            : compact
              ? (written ?? 'The backend marked the invocation succeeded.')
              : isVariations
                ? 'The variations were recorded. They are queued or still being submitted, not finished.'
                : outcome.inProgress
                  ? 'The submission is in progress and is not yet confirmed as queued.'
                  : 'The backend confirmed the submitted run.'
          : finalStatus === 'rejected'
            ? 'The proposal was rejected.'
            : 'The server response was received.';
    } catch (error) {
      status = 'pending';
      problem = asProblem(
        error,
        body.decision === 'reject'
          ? 'Could not reject the proposal'
          : isCancel
            ? 'Could not request the cancellation'
            : compact
              ? 'Could not send the decision'
              : 'Could not submit the decision',
      );
      if (
        error instanceof ApiProblemError &&
        (error.status === 409 || error.status === 422)
      )
        applyReplacement(problem);
      announcement =
        problem.detail ?? problem.title ?? 'The decision was not accepted.';
    } finally {
      busy = false;
    }
  }

  function confirm() {
    if (!previewToken) return;
    void decide({ decision: 'confirm', preview_token: previewToken });
  }

  function confirmEdit() {
    if (!editReady || !reviewedArguments) return;
    void decide({
      decision: 'edit',
      arguments: reviewedArguments,
      preview_token: editPreviewToken,
    });
  }

  function reject() {
    void decide({
      decision: 'reject',
      reason: rejectReason.trim() || undefined,
    });
  }
</script>

{#snippet modelCheck(check: ModelCheck)}
  <p class="model-check" class:model-warning={check.status !== 'verified'}>
    {#if check.status === 'verified'}
      <StatusBadge tone="success" label="Verified" />
    {:else}
      <StatusBadge
        tone="warning"
        label={check.status === 'failed' ? 'Rejected' : 'Not checked'}
      />
    {/if}
    {#if check.status === 'verified'}
      Model files: verified against ComfyUI
      {#each check.files as file (file.parameter)}
        <code>{file.parameter} = {file.value}</code>
      {/each}
    {:else if check.status === 'not_performed'}
      Model files not checked: {check.reason ?? 'ComfyUI could not be asked.'}
      {#each check.files as file (file.parameter)}
        <code>{file.parameter} = {file.value}</code>
      {/each}
    {:else if check.status === 'not_applicable'}
      No model file selected through a parameter. Loader nodes written into the
      graph are not checked.
    {:else}
      Model files rejected: {check.reason ?? 'not installed.'}
    {/if}
  </p>
{/snippet}

{#snippet pinList(shown: RunPins, showNone: boolean)}
  {#if shown.modelCheck}{@render modelCheck(shown.modelCheck)}{/if}
  {#if shown.profile || shown.character || showNone}
    <dl class="pinned">
      {#if shown.profile}
        <dt>Checkpoint profile</dt>
        <dd>
          <code>{shown.profile.id}</code>
          {#if shown.profile.revision}
            revision <code>{shown.profile.revision}</code>
          {/if}
          {#if shown.profile.ignored.length}
            <span class="source"
              >not applied, the workflow lacks: {shown.profile.ignored.join(
                ', ',
              )}</span
            >
          {/if}
        </dd>
      {:else if showNone}
        <dt>Checkpoint profile</dt>
        <dd>(none)</dd>
      {/if}
      {#if shown.character}
        <dt>Character</dt>
        <dd>
          {#if shown.character.name}<strong>{shown.character.name}</strong>{/if}
          <code>{shown.character.id}</code>, spec version
          <code>{shown.character.specVersion}</code>
          {#if characterIsOutdated(shown.character)}
            <span class="source"
              >not the latest spec version (latest is {shown.character
                .latestSpecVersion})</span
            >
          {/if}
        </dd>
      {:else if showNone}
        <dt>Character</dt>
        <dd>(none)</dd>
      {/if}
    </dl>
  {/if}
{/snippet}

<section
  class:needs-attention={workflowChanged}
  class:compact={compactTier}
  class="confirmation-card"
  aria-labelledby={`${uid}-title`}
>
  <header>
    <div>
      <p class="eyebrow">{copy.eyebrow}</p>
      <h3 id={`${uid}-title`}>{copy.title}</h3>
    </div>
    <StatusBadge {...confirmationStatusBadge(status)} />
  </header>

  <div class="confirmation-body">
    {#if status === 'pending'}
      <p class="not-submitted">
        <strong>{copy.notDone}</strong>
        {copy.pending}
      </p>
    {:else if status === 'invoking'}
      <p role="status">{copy.busy}</p>
    {:else if status === 'succeeded' && compact}
      {#if written}
        <p class="success" role="status">{written}</p>
        {#if writtenUpload}<p><UploadValue value={writtenUpload} /></p>{/if}
      {:else}
        <p role="status">
          The backend marked the invocation succeeded, but the result does not
          say what was written. Check the character before proposing it again.
        </p>
      {/if}
      {#if compactView?.undoable}
        <p class="note">
          This can be undone: ask the assistant to propose the undo. It needs
          its own confirmation.
        </p>
      {/if}
    {:else if status === 'succeeded' && isCancel}
      <p class="success" role="status">{CANCELLATION_REQUESTED}.</p>
      {#if outcome.status}
        <p class="note">
          Status reported with the result: <code>{outcome.status}</code>
        </p>
      {/if}
      {#if runId}
        <a class="ui-button" href={`#/runs/${encodeURIComponent(runId)}`}
          >Open run {runId}</a
        >
      {:else}
        <p role="status">
          The backend marked the invocation succeeded, but no run ID is
          available. Check Jobs.
        </p>
      {/if}
    {:else if status === 'succeeded' && batch}
      {#if batch.items.length === 0}
        <p role="status">
          The backend marked the invocation succeeded, but no runs were
          reported. Check Jobs.
        </p>
      {:else if batch.inProgress}
        <p role="status">
          Some variations are still being submitted and are not yet confirmed as
          queued. Check each run's status.
        </p>
      {:else}
        <p class="success" role="status">
          The backend accepted every variation. They are queued, not finished.
        </p>
      {/if}
      {#if batch.note}<p class="note">{batch.note}</p>{/if}
      <ul class="variations">
        {#each batch.items as item (item.index)}
          <li>
            Item {item.index}:
            {#if item.runId}
              <a href={`#/runs/${encodeURIComponent(item.runId)}`}
                >{item.runId}</a
              >
            {:else}
              no run
            {/if}
            <span class="source">{item.status}</span>
            {#if item.error}<span class="error-text">{item.error}</span>{/if}
          </li>
        {/each}
      </ul>
      {#if batch.batchId}
        <p class="note">Batch <code>{batch.batchId}</code></p>
      {/if}
    {:else if status === 'succeeded' && runId && outcome.inProgress}
      <p role="status">
        The submission is in progress and is not yet confirmed as queued. Check
        the run's status.
      </p>
      <a class="ui-button" href={`#/runs/${encodeURIComponent(runId)}`}
        >Open run {runId}</a
      >
    {:else if status === 'succeeded' && runId}
      <p class="success" role="status">
        The backend confirmed the submitted run.
      </p>
      <a class="ui-button primary" href={`#/runs/${encodeURIComponent(runId)}`}
        >Open run {runId}</a
      >
    {:else if status === 'succeeded'}
      <p role="status">
        The backend marked the invocation succeeded, but no run ID is available.
        Check Jobs.
      </p>
    {:else if status === 'failed'}
      <p class="error-text" role="alert">
        {copy.failed}
        {invocationError}
      </p>
    {:else if status === 'outcome_unknown'}
      <p class="unknown" role="alert">{copy.unknown}</p>
      {#if invocationError}<p class="note">{invocationError}</p>{/if}
    {:else if status === 'rejected'}
      <p role="status">{copy.rejected}</p>
    {:else if status === 'expired'}
      <p role="status">{copy.expired}</p>
    {/if}

    {#if status === 'succeeded' && !isCancel && !compact && preview === undefined}
      {#if outcome.status}
        <p class="note">
          Status reported with the result: <code>{outcome.status}</code>
        </p>
      {/if}
      {@render pinList(outcome.pins, false)}
    {/if}

    {#if workflowChanged}
      <div class="changed" role="alert">{copy.changed}</div>
    {/if}

    {#if cancel}
      <dl class="pinned">
        <dt>Run</dt>
        <dd><code>{cancel.runId}</code></dd>
        <dt>Current status</dt>
        <dd><code>{cancel.status}</code></dd>
        {#if cancel.workflowId}
          <dt>Workflow</dt>
          <dd>
            <code>{cancel.workflowId}</code>
            {#if cancel.workflowRevision}
              revision <code>{cancel.workflowRevision}</code>
            {/if}
          </dd>
        {/if}
        {#if cancel.createdAt}
          <dt>Created</dt>
          <dd><code>{cancel.createdAt}</code></dd>
        {/if}
        {#if cancel.batchId}
          <dt>Batch</dt>
          <dd><code>{cancel.batchId}</code></dd>
        {/if}
      </dl>
      {@render pinList({ inherited: [], character: cancel.character }, false)}
      <p class="note">
        This asks ComfyUI to stop the run. It is cancelled only when its status
        says so.
      </p>
    {:else if proposal}
      {#if rerun}
        <p class="label">
          Changes against run
          <a href={`#/runs/${encodeURIComponent(rerun.sourceRunId)}`}
            >{rerun.sourceRunId}</a
          >
        </p>
        <dl class="parameters">
          {#each rerun.diff as row (row.parameter)}
            <dt>{row.parameter}</dt>
            <dd>
              <UploadValue value={row.before} json={false} /> → <UploadValue
                value={row.after}
                json={false}
              />
              {#if row.source}<span class="source">{row.source}</span>{/if}
            </dd>
          {/each}
          {#if rerun.characterChange}
            <dt>character</dt>
            <dd>
              {rerun.characterChange.before} → {rerun.characterChange.after}
            </dd>
          {/if}
        </dl>
        {#if rerun.carriedImages.length}
          <p class="note">
            Image inputs carried unchanged from the source run:
          </p>
          <dl class="parameters">
            {#each rerun.carriedImages as image (image.parameter)}
              <dt>{image.parameter}</dt>
              <dd><UploadValue value={image.value} json={false} /></dd>
            {/each}
          </dl>
        {/if}
      {/if}
      <dl class="pinned">
        <dt>Workflow</dt>
        <dd><code>{proposal.workflow_id}</code></dd>
        <dt>Pinned revision</dt>
        <dd><code>{proposal.workflow_revision}</code></dd>
        <dt>Preset</dt>
        <dd><code>{proposal.preset ?? '(none)'}</code></dd>
      </dl>
      {@render pinList(pins, pins.effective !== undefined)}
      <div>
        <p class="label">Every effective value</p>
        {#if pins.effective}
          <dl class="parameters">
            {#each pins.effective as row (row.parameter)}
              <dt>{row.parameter}</dt>
              <dd>
                <UploadValue value={row.value} />
                <span class="source"
                  >{sourceLabel(row.source, row.profile)}</span
                >
              </dd>
            {/each}
          </dl>
          {#if pins.inherited.length}
            <p class="label">Inherited workflow inputs, also submitted</p>
            <dl class="parameters">
              {#each pins.inherited as row (row.parameter)}
                <dt>{row.parameter}</dt>
                <dd>
                  <UploadValue value={row.value} />
                  <span class="source"
                    >{row.source}{row.node
                      ? `, node ${row.node} input ${row.input ?? ''}`
                      : ''}</span
                  >
                </dd>
              {/each}
            </dl>
          {/if}
        {:else}
          <dl class="parameters">
            {#each Object.entries(proposal.parameters) as [name, value] (name)}
              <dt>{name}</dt>
              <dd><UploadValue {value} /></dd>
            {/each}
          </dl>
        {/if}
      </div>
    {:else if variations}
      <dl class="pinned">
        <dt>Workflow</dt>
        <dd>
          <code>{asRecord(preview)?.workflow_id}</code>
          revision <code>{asRecord(preview)?.workflow_revision}</code>
        </dd>
        <dt>Preset</dt>
        <dd><code>{asRecord(preview)?.preset ?? '(none)'}</code></dd>
      </dl>
      {@render pinList(pins, true)}
      <p class="label">
        {variations.itemCount} variations of <code>{variations.parameter}</code>
        ({variations.kind})
      </p>
      {#if variations.derivation}<p class="note">
          {variations.derivation}
        </p>{/if}
      <ol class="variations">
        {#each variations.items as item (item.index)}
          <li>
            {#each item.differs as difference (difference.parameter)}
              <code>{difference.parameter} = {difference.value}</code>
            {/each}
          </li>
        {/each}
      </ol>
      <p class="label">Shared by every item</p>
      <dl class="parameters">
        {#each variations.shared as row (row.parameter)}
          <dt>{row.parameter}</dt>
          <dd>
            <UploadValue value={row.value} />
            <span class="source">{sourceLabel(row.source, row.profile)}</span>
          </dd>
        {/each}
      </dl>
      {#if pins.inherited.length}
        <p class="label">Inherited workflow inputs, also submitted</p>
        <dl class="parameters">
          {#each pins.inherited as row (row.parameter)}
            <dt>{row.parameter}</dt>
            <dd>
              <UploadValue value={row.value} />
              <span class="source">{row.source}</span>
            </dd>
          {/each}
        </dl>
      {/if}
    {:else if compactView}
      {#if compactView.headline}<p class="headline">
          {compactView.headline}
        </p>{/if}
      {#if compactView.rows.length}
        <dl class="parameters">
          {#each compactView.rows as row (row.label)}
            <dt>{row.label}</dt>
            <dd><UploadValue value={row.value} json={false} /></dd>
          {/each}
        </dl>
      {/if}
      {#if compactView.undoable && pending}
        <p class="note">
          Undoable afterwards: ask the assistant to propose the undo.
        </p>
      {/if}
      <details class="raw">
        <summary>Full preview (raw)</summary>
        <pre><code>{formatExactJson(preview)}</code></pre>
      </details>
    {:else if preview !== undefined}
      <p class="label">Preview</p>
      <pre><code>{formatExactJson(preview)}</code></pre>
    {/if}

    {#if issues.length}
      <div class="issues" role="alert">
        <strong>Issues</strong>
        <ul>
          {#each issues as issue, index (index)}<li>
              {displayIssue(issue)}
            </li>{/each}
        </ul>
      </div>
    {/if}

    {#if generated?.href}
      <a class="ui-button" href={generated.href}>Open in Generate</a>
      <p class="note">
        This only prefills Generate. It does not submit a run, and it does not
        carry the checkpoint profile pin or the character link.
      </p>
    {:else if generated?.error}
      <Button disabled>Open in Generate</Button>
      <p class="disabled-reason" role="status">
        Open in Generate is unavailable: {generated.error}
      </p>
    {/if}

    {#if problem}<ProblemDetails {problem} />{/if}
    {#if pending}
      <div class="actions">
        <Button disabled={busy} onclick={openEditor}>Edit</Button>
        <Button disabled={busy} onclick={() => (rejectOpen = true)}
          >{copy.dismiss}</Button
        >
        <Button
          variant="primary"
          disabled={busy || !previewToken}
          aria-busy={busy}
          onclick={confirm}
        >
          {workflowChanged ? copy.replacement : copy.confirm}
        </Button>
      </div>
    {/if}
  </div>
  <span class="visually-hidden" aria-live="polite">{announcement}</span>
</section>

<Dialog
  bind:open={editOpen}
  title={copy.editTitle}
  description="Preview the edit and review every effective value before confirming it."
>
  <div class="editor" aria-busy={editorBusy}>
    {#if editorProblem}<ProblemDetails problem={editorProblem} />{/if}
    {#if editorFallback}
      <label class="editor-label" for={`${uid}-editor-json`}
        >Arguments (exact JSON)</label
      >
      <textarea
        id={`${uid}-editor-json`}
        rows="12"
        class="ui-control"
        value={editorText}
        oninput={(event) => updateJson(event.currentTarget.value)}
      ></textarea>
    {:else}
      {#each schemaFields as field (field.name)}
        <label class="editor-label" for={`${uid}-editor-${field.name}`}
          >{field.name}{field.required ? ' (required)' : ''}</label
        >
        {#if field.type === 'object' || field.type === 'array'}
          <textarea
            id={`${uid}-editor-${field.name}`}
            rows="6"
            class="ui-control"
            value={fieldValue(field.name)}
            oninput={(event) =>
              updateField(field.name, event.currentTarget.value)}
          ></textarea>
        {:else if field.type === 'boolean'}
          <select
            id={`${uid}-editor-${field.name}`}
            class="ui-control"
            value={fieldValue(field.name)}
            onchange={(event) =>
              updateField(field.name, event.currentTarget.value)}
          >
            <option value="">Unset</option><option value="true">true</option
            ><option value="false">false</option>
          </select>
        {:else}
          <input
            id={`${uid}-editor-${field.name}`}
            class="ui-control"
            value={fieldValue(field.name)}
            oninput={(event) =>
              updateField(field.name, event.currentTarget.value)}
          />
        {/if}
      {/each}
      <Button onclick={showJsonEditor}>Use exact JSON editor</Button>
    {/if}
    <Button disabled={editorBusy} aria-busy={editorBusy} onclick={previewEdit}
      >{editorBusy ? 'Previewing…' : 'Preview edit'}</Button
    >

    {#if editPreview !== undefined}
      <section
        class="edit-preview"
        aria-live="polite"
        aria-label="Edited effective values"
      >
        <p>
          <strong>Edited preview.</strong> These values have not been {compact
            ? 'written'
            : 'submitted'}.
        </p>
        <pre><code>{formatExactJson(editPreview)}</code></pre>
      </section>
    {/if}
    {#if previewStale && !editReady}
      <p class="disabled-reason" role="status">
        The arguments changed after preview. Preview the edit again before
        confirming.
      </p>
    {/if}
    <div class="actions">
      <Button onclick={() => (editOpen = false)}>Cancel edit</Button>
      <Button
        variant="primary"
        disabled={!editReady || busy}
        onclick={confirmEdit}>Confirm edit</Button
      >
    </div>
  </div>
</Dialog>

<Dialog
  bind:open={rejectOpen}
  title={copy.rejectTitle}
  description={copy.rejectNote}
>
  <label class="editor-label" for={`${uid}-reject-reason`}
    >Reason (optional)</label
  >
  <textarea
    id={`${uid}-reject-reason`}
    rows="4"
    class="ui-control"
    bind:value={rejectReason}
  ></textarea>
  <div class="actions">
    <Button onclick={() => (rejectOpen = false)}>Keep reviewing</Button>
    <Button disabled={busy} onclick={reject}>{copy.rejectConfirm}</Button>
  </div>
</Dialog>

<style>
  .confirmation-card {
    display: grid;
    gap: var(--space-3);
    border: 1px solid var(--accent);
    border-radius: var(--radius-panel);
    overflow: hidden;
  }
  .compact {
    gap: var(--space-1);
    font-size: var(--text-small);
  }
  .compact header,
  .compact .confirmation-body {
    padding: var(--space-2);
    gap: var(--space-2);
  }
  .headline {
    font-weight: var(--weight-strong);
  }
  .variations {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding-left: var(--space-4);
    overflow-wrap: anywhere;
  }
  .raw summary {
    cursor: pointer;
    color: var(--muted);
  }
  .needs-attention {
    border-color: var(--danger);
  }
  header,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  header {
    justify-content: space-between;
    padding: var(--space-3);
    background: var(--subtle);
  }
  header h3,
  header p,
  .confirmation-body > p,
  .editor > p {
    margin: 0;
  }
  .confirmation-body,
  .editor {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-3);
  }
  .eyebrow,
  .label,
  .note,
  .disabled-reason {
    color: var(--muted);
    font-size: var(--text-small);
  }
  .eyebrow {
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }
  .error-text {
    color: var(--danger);
  }
  .not-submitted,
  .changed,
  .edit-preview {
    padding: var(--space-2);
    background: var(--subtle);
    border-radius: var(--radius-control);
  }
  .changed,
  .issues {
    border: 1px solid var(--danger);
  }
  .changed {
    display: grid;
    gap: var(--space-1);
  }
  .issues {
    padding: var(--space-2);
    border-radius: var(--radius-control);
  }
  .issues ul {
    margin: var(--space-1) 0 0;
    padding-inline-start: 1.25rem;
  }
  dl {
    display: grid;
    grid-template-columns: minmax(8rem, max-content) minmax(0, 1fr);
    gap: var(--space-1) var(--space-3);
    margin: 0;
  }
  dt {
    font-weight: var(--weight-strong);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  pre {
    margin: 0;
    max-inline-size: 100%;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .actions {
    justify-content: flex-end;
  }
  .editor-label {
    font-weight: var(--weight-strong);
  }
  .editor textarea,
  .editor input,
  .editor select {
    inline-size: 100%;
  }
  .source {
    color: var(--muted);
    font-size: var(--text-small);
    margin-inline-start: var(--space-2);
  }
  .model-warning {
    color: var(--warning);
  }
  .unknown {
    color: var(--danger);
    font-weight: var(--weight-strong);
  }
</style>
