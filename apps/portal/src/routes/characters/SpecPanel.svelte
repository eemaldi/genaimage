<script lang="ts">
  import { untrack } from 'svelte';
  import { api, ApiProblemError } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import Input from '../../lib/ui/Input.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import { createKeys } from './keys';
  import { isDefinitive, toProblem } from './problem';
  import SpecDiff from './SpecDiff.svelte';
  import SpecEditor from './SpecEditor.svelte';
  import SpecVersions from './SpecVersions.svelte';
  import {
    draftProblems,
    emptyDraft,
    sameSpec,
    toDraft,
    toSpec,
    type Draft,
    type Spec,
  } from './spec';

  type Character = components['schemas']['CharacterResponse'];
  type SpecVersion = components['schemas']['SpecVersionResponse'];
  let {
    character,
    latest,
    saved,
  }: {
    character: Character;
    latest?: SpecVersion;
    saved: (version: SpecVersion) => void;
  } = $props();

  const keys = createKeys(`${untrack(() => character.id)}:spec`);
  const emptySpec = toSpec(emptyDraft());
  let base = $state.raw<SpecVersion | undefined>(untrack(() => latest));
  let draft = $state<Draft>(untrack(() => toDraft(latest?.spec ?? emptySpec)));
  let note = $state('');
  let showErrors = $state(false);
  let saving = $state(false);
  let problem = $state<Problem>();
  let unsure = $state(false);
  let status = $state('');
  let conflict = $state.raw<SpecVersion>();
  let conflictProblem = $state<Problem>();
  let versionsKey = $state(0);

  let baseSpec = $derived<Spec>(base?.spec ?? emptySpec);
  let spec = $derived(toSpec(draft));
  let dirty = $derived(!sameSpec(baseSpec, spec));
  let problems = $derived(showErrors ? draftProblems(draft) : {});
  let target = $derived(base ? base.version + 1 : 1);

  function body() {
    return {
      ...(base ? { based_on: base.version } : {}),
      spec,
      ...(note ? { note } : {}),
    };
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (saving) return;
    showErrors = true;
    if (Object.keys(draftProblems(draft)).length) return;
    const request = body();
    // The same reviewed request keeps its key until the outcome is definitive.
    const key = keys.next(JSON.stringify(request));
    saving = true;
    problem = undefined;
    conflict = undefined;
    unsure = false;
    status = '';
    try {
      const version = await api.createCharacterSpec(character.id, request, key);
      keys.settle();
      adopt(version);
      status = `Saved as version ${version.version}. Earlier versions are kept unchanged.`;
      note = '';
      showErrors = false;
      versionsKey++;
    } catch (failure) {
      if (isDefinitive(failure)) keys.settle();
      else unsure = true;
      if (
        failure instanceof ApiProblemError &&
        failure.status === 409 &&
        failure.type === 'urn:genaimage:problem:character-spec-conflict'
      )
        await showConflict(failure);
      else problem = toProblem(failure, 'Could not save the spec');
    } finally {
      saving = false;
    }
  }

  function adopt(version: SpecVersion) {
    base = version;
    draft = toDraft(version.spec);
    saved(version);
  }

  async function showConflict(failure: ApiProblemError) {
    const newest = failure.problem.latest;
    if (typeof newest !== 'number') {
      problem = failure.problem;
      return;
    }
    try {
      conflict = await api.getCharacterSpec(character.id, newest);
      saved(conflict);
    } catch (loading) {
      conflictProblem = toProblem(loading, `Could not load version ${newest}`);
    }
  }

  function rebase() {
    if (!conflict) return;
    base = conflict;
    conflict = undefined;
    status = `Rebased on version ${base.version}. Your draft is unchanged: review the differences and save it as version ${base.version + 1}.`;
  }

  function useNewer() {
    if (!conflict) return;
    adopt(conflict);
    conflict = undefined;
    status = `Discarded your edits and loaded version ${base!.version}.`;
  }

  function discard() {
    draft = toDraft(baseSpec);
    showErrors = false;
    problem = undefined;
    status = 'Discarded the unsaved changes.';
  }

  function startFrom(version: SpecVersion) {
    if (dirty) {
      status =
        'You have unsaved changes. Save or discard them before starting from another version.';
      return;
    }
    // Keep the base the author last saw: a newer version is then reported, not overwritten.
    draft = toDraft(version.spec);
    status = `Loaded version ${version.version} into the editor. Saving creates version ${target}.`;
    showErrors = false;
    document.getElementById('spec-editor-heading')?.focus();
  }
</script>

<section aria-labelledby="spec-editor-heading">
  <h2 id="spec-editor-heading" tabindex="-1">
    {base
      ? `Edit the spec (from version ${base.version})`
      : 'Write the first spec version'}
  </h2>
  <p>
    A save never edits a version: it appends version {target}. Saving is refused
    if someone else saved a newer version first.
  </p>
  <form onsubmit={save}>
    <SpecEditor bind:draft {problems} disabled={saving} />
    <Input
      label="Note for this version (optional)"
      bind:value={note}
      maxlength={1000}
      hint="Say what changed and why."
    />
    <div class="actions">
      <Button
        type="submit"
        variant="primary"
        disabled={saving || (!!base && !dirty)}
        >{unsure
          ? `Retry saving version ${target} with the same key`
          : `Save as version ${target}`}</Button
      >
      <Button onclick={discard} disabled={saving || !dirty}
        >Discard unsaved changes</Button
      >
    </div>
    {#if base && !dirty}<p>No unsaved changes.</p>{/if}
  </form>
  <p role="status">{status}</p>
  {#if unsure}
    <p role="status">
      The outcome of the last save is unknown. Retrying sends the same request
      with the same Idempotency-Key, so it can never save the version twice.
    </p>
  {/if}
  {#if problem}<ProblemDetails {problem} />{/if}
  {#if conflictProblem}<ProblemDetails problem={conflictProblem} />{/if}
  {#if conflict}
    <section class="conflict" aria-labelledby="conflict-heading" role="alert">
      <h3 id="conflict-heading">Version {conflict.version} already exists</h3>
      <p>
        You edited from version {base?.version ?? 'none'}, but version {conflict.version}
        was saved since. Nothing was written. Choose how to continue.
      </p>
      <h4>Changed in version {conflict.version} since your base</h4>
      <SpecDiff
        before={baseSpec}
        after={conflict.spec}
        empty="The newer version has the same content as your base."
      />
      <h4>What saving your draft would change in version {conflict.version}</h4>
      <SpecDiff
        before={conflict.spec}
        after={spec}
        empty="Your draft matches the newer version."
      />
      <div class="actions">
        <Button variant="primary" onclick={rebase}
          >Keep my draft on top of version {conflict.version}</Button
        >
        <Button onclick={useNewer}
          >Discard my edits and use version {conflict.version}</Button
        >
      </div>
    </section>
  {/if}
</section>

<SpecVersions characterId={character.id} refreshKey={versionsKey} {startFrom} />

<style>
  form {
    display: grid;
    gap: var(--space-3);
    max-width: 52rem;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .conflict {
    border: 2px solid var(--danger);
    border-radius: var(--radius-panel);
    padding: var(--space-4);
    background: var(--danger-surface);
    max-width: 52rem;
  }
</style>
