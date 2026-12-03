<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Thumbnail from '../gallery/Thumbnail.svelte';
  import { createKeys } from './keys';
  import { isDefinitive, toProblem } from './problem';
  import SpecReviewDialog from './SpecReviewDialog.svelte';

  type Output = components['schemas']['OutputResponse'];
  type Decision = components['schemas']['DecisionResponse'];
  type Choice = components['schemas']['CharacterDecision'];

  let {
    output,
    label,
    characterId,
    specVersion,
    decision: known,
    decided,
    vary,
    unlinked = false,
  }: {
    output: Output;
    label: string;
    characterId: string;
    /** The current spec version: decisions and reviews are made against it. */
    specVersion: number;
    /** A decision the caller already holds; otherwise it is read for this output. */
    decision?: Decision;
    decided?: (decision: Decision) => void;
    vary?: (output: Output) => void;
    /** The output comes from a batch that was not linked to this character. */
    unlinked?: boolean;
  } = $props();

  // One key per output and decision kind, so retrying a decision always finds its own unsettled key.
  const keySets = new SvelteMap<Choice, ReturnType<typeof createKeys>>();
  const keysFor = (choice: Choice) => {
    let keys = keySets.get(choice);
    if (!keys) {
      const scope = untrack(
        () => `${characterId}:decision:${output.id}:${choice}`,
      );
      keys = createKeys(scope);
      keySets.set(choice, keys);
    }
    return keys;
  };
  let loaded = $state<Decision | null | undefined>();
  let problem = $state<Problem>();
  let busy = $state(false);
  let unsure = $state(false);
  let status = $state('');
  let reviewOpen = $state(false);
  let decision = $derived(loaded !== undefined ? loaded : (known ?? undefined));
  let verdict = $derived(
    decision === undefined
      ? undefined
      : decision && decision.decision !== 'cleared'
        ? decision.decision
        : 'none',
  );

  onMount(() => {
    if (known) return;
    const controller = new AbortController();
    api
      .listCharacterDecisions(
        characterId,
        { output_id: output.id, limit: 1 },
        { signal: controller.signal },
      )
      .then(({ decisions }) => {
        if (!controller.signal.aborted) loaded = decisions[0] ?? null;
      })
      .catch((failure: unknown) => {
        if (!controller.signal.aborted)
          problem = toProblem(failure, 'Could not read the decision');
      });
    return () => controller.abort();
  });

  async function decide(choice: Choice) {
    if (busy) return;
    const body = {
      output_id: output.id,
      spec_version: specVersion,
      decision: choice,
    };
    // A retry of the same click keeps its key; a new decision gets a new one.
    const keys = keysFor(choice);
    const key = keys.next(JSON.stringify(body));
    busy = true;
    problem = undefined;
    unsure = false;
    try {
      const recorded = await api.recordCharacterDecision(
        characterId,
        body,
        key,
      );
      keys.settle();
      loaded = recorded;
      status = `Recorded “${choice}” for ${label} against spec version ${specVersion}.`;
      decided?.(recorded);
    } catch (failure) {
      if (isDefinitive(failure)) keys.settle();
      else unsure = true;
      problem = toProblem(failure, 'Could not record the decision');
    } finally {
      busy = false;
    }
  }
</script>

<article aria-label={label}>
  <a class="frame" href={`#/runs/${encodeURIComponent(output.run_id)}`}
    ><span class="visually-hidden">Open the run of {label}</span><Thumbnail
      {output}
    /></a
  >
  <p class="caption">{label}</p>
  <p class="state" data-state={verdict ?? 'loading'}>
    {#if verdict === undefined}Reading decision…
    {:else if verdict === 'none'}Not decided
    {:else}
      {verdict === 'approved' ? 'Approved' : 'Rejected'} against spec version {decision!
        .spec_version}{decision!.spec_version < specVersion
        ? ` (an older version; the current spec is version ${specVersion})`
        : ''}
    {/if}
  </p>
  <div class="buttons">
    <Button
      aria-label={`Approve ${label}`}
      aria-pressed={verdict === 'approved'}
      disabled={busy || verdict === undefined}
      onclick={() => decide('approved')}>Approve</Button
    >
    <Button
      aria-label={`Reject ${label}`}
      aria-pressed={verdict === 'rejected'}
      disabled={busy || verdict === undefined}
      onclick={() => decide('rejected')}>Reject</Button
    >
    <Button
      aria-label={`Clear the decision on ${label}`}
      disabled={busy || (verdict !== 'approved' && verdict !== 'rejected')}
      onclick={() => decide('cleared')}>Clear</Button
    >
    <Button
      aria-label={`Review ${label} against the spec`}
      onclick={() => (reviewOpen = true)}>Spec review</Button
    >
    {#if vary}<Button aria-label={`Vary ${label}`} onclick={() => vary(output)}
        >Vary this</Button
      >{/if}
  </div>
  {#if unlinked}
    <p class="note">
      This variation is not linked to the character. Your decision is recorded
      against the current spec version ({specVersion}), which may not be the
      version it was prompted from.
    </p>
  {/if}
  <p class="visually-hidden" role="status">{status}</p>
  {#if unsure}<p role="status">
      The outcome is unknown. Press the same button again to retry with the same
      key.
    </p>{/if}
  {#if problem}<ProblemDetails {problem} />{/if}
</article>
{#if reviewOpen}
  <SpecReviewDialog
    bind:open={reviewOpen}
    outputId={output.id}
    {characterId}
    {specVersion}
  />
{/if}

<style>
  article {
    margin: 0;
    display: grid;
    gap: var(--space-2);
    align-content: start;
    padding: var(--space-2);
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
  }
  .frame {
    display: block;
    height: 12rem;
  }
  .caption,
  .state {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .state {
    font-size: var(--text-small);
    color: var(--muted);
  }
  .state[data-state='approved'] {
    color: var(--accent);
    font-weight: var(--weight-strong);
  }
  .state[data-state='rejected'] {
    color: var(--danger);
  }
  .note {
    margin: 0;
    font-size: var(--text-small);
    color: var(--muted);
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
</style>
