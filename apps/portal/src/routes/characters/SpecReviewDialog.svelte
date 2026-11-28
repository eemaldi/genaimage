<script lang="ts">
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import Dialog from '../../lib/ui/Dialog.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import { toProblem } from './problem';
  import ReviewCard from './ReviewCard.svelte';

  type Annotation = components['schemas']['OutputAnnotationResponse'];
  let {
    open = $bindable(false),
    outputId,
    characterId,
    specVersion,
  }: {
    open?: boolean;
    outputId: string;
    characterId: string;
    specVersion: number;
  } = $props();

  let reviews = $state.raw<Annotation[]>([]);
  let loading = $state(false);
  let running = $state(false);
  let problem = $state<Problem>();
  let status = $state('');
  const shown = 10;

  const isReview = (item: Annotation) =>
    item.kind === 'spec_review' &&
    item.spec_review?.character_id === characterId;

  $effect(() => {
    if (!open) return;
    const controller = new AbortController();
    loading = true;
    problem = undefined;
    api
      .getOutputAnnotations(outputId, { signal: controller.signal })
      .then(({ annotations }) => {
        if (controller.signal.aborted) return;
        reviews = annotations.filter(isReview).sort((a, b) => b.id - a.id);
      })
      .catch((failure: unknown) => {
        if (!controller.signal.aborted)
          problem = toProblem(failure, 'Could not load earlier reviews');
      })
      .finally(() => {
        if (!controller.signal.aborted) loading = false;
      });
    return () => controller.abort();
  });

  async function run() {
    if (running) return;
    running = true;
    problem = undefined;
    status = '';
    try {
      const annotation = await api.reviewOutputAgainstSpec(outputId, {
        character_id: characterId,
        spec_version: specVersion,
      });
      reviews = [
        annotation,
        ...reviews.filter((item) => item.id !== annotation.id),
      ];
      status = `Stored a review against spec version ${specVersion}. It is the model’s opinion; approve or reject separately.`;
    } catch (failure) {
      problem = toProblem(failure, 'Could not review the output');
    } finally {
      running = false;
    }
  }
</script>

<Dialog bind:open title="Review against the spec">
  <p>
    The vision model compares this output with spec version {specVersion}. Its
    answer is an opinion, never an approval, and a missing vision model is
    reported, not replaced by the text model.
  </p>
  <Button variant="primary" onclick={run} disabled={running}
    >{running ? 'Reviewing…' : `Review against version ${specVersion}`}</Button
  >
  <p role="status">{status}</p>
  {#if problem}<ProblemDetails {problem} />{/if}
  {#if loading}<p role="status">Loading earlier reviews…</p>{/if}
  {#each reviews.slice(0, shown) as annotation (annotation.id)}
    <ReviewCard {annotation} latestVersion={specVersion} />
  {/each}
  {#if reviews.length > shown}<p>
      {reviews.length - shown} older reviews are not shown.
    </p>{/if}
  {#if !loading && !reviews.length && !problem}<p>
      No spec reviews of this output yet.
    </p>{/if}
  <Button onclick={() => (open = false)}>Close</Button>
</Dialog>
