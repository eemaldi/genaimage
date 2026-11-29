<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Generations from './Generations.svelte';
  import GuidedForm from './GuidedForm.svelte';
  import {
    isPackWorkflow,
    variationSourceFromRun,
    type Template,
    type VariationSource,
    type WorkflowSummary,
  } from './guided';
  import { toProblem } from './problem';
  import {
    loadPending,
    loadRecent,
    rememberGeneration,
    type Generation,
  } from './storage';
  import Variations from './Variations.svelte';

  type Character = components['schemas']['CharacterResponse'];
  type SpecVersion = components['schemas']['SpecVersionResponse'];
  type Output = components['schemas']['OutputResponse'];
  type Reference = components['schemas']['ReferenceResponse'];

  let {
    character,
    latest,
    decided,
    editSpec,
  }: {
    character: Character;
    latest?: SpecVersion;
    decided: () => void;
    editSpec: () => void;
  } = $props();

  const order = [
    'character-portrait',
    'character-sketch-to-image',
    'character-inpaint',
    'character-turnaround',
  ];
  type Loaded = {
    workflows: WorkflowSummary[];
    templates: Template[];
    checkpoints: components['schemas']['CheckpointsResponse'];
    references: Reference[];
    moreReferences: boolean;
  };
  let loaded = $state.raw<Loaded>();
  let problem = $state<Problem>();
  let source = $state.raw<VariationSource>();
  let varyProblem = $state<Problem>();
  let varying = $state('');
  // An unsettled batch from an earlier visit is shown even before any variation is set up.
  const unsettledBatch = untrack(() => !!loadPending(character.id, 'batch'));
  let generations = $state.raw<Generation[]>([]);
  let controller: AbortController | undefined;

  async function load() {
    controller?.abort();
    const current = (controller = new AbortController());
    const { signal } = current;
    problem = undefined;
    try {
      const [catalogue, templates, checkpoints, references] = await Promise.all(
        [
          api.listWorkflows({ signal }),
          api.listTemplates({ signal }),
          api.checkpoints({ signal }),
          api.listCharacterReferences(character.id, { limit: 200 }, { signal }),
        ],
      );
      if (signal.aborted) return;
      const rank = (id: string) =>
        order.includes(id) ? order.indexOf(id) : order.length;
      loaded = {
        workflows: catalogue.workflows
          .filter(isPackWorkflow)
          .sort((a, b) => rank(a.id) - rank(b.id)),
        templates: templates.templates,
        checkpoints,
        references: references.references,
        moreReferences: !!references.next_cursor,
      };
    } catch (failure) {
      if (!signal.aborted)
        problem = toProblem(failure, 'Could not load the generation options');
    }
  }
  onMount(() => {
    generations = loadRecent(character.id);
    if (latest) void load();
    return () => controller?.abort();
  });
  // Load once a first spec version exists.
  $effect(() => {
    if (latest && !loaded && !controller) void load();
  });

  function track(generation: Generation) {
    generations = rememberGeneration(character.id, generation);
  }

  async function startVariations(next: VariationSource) {
    source = next;
    varyProblem = undefined;
    await tick();
  }

  async function vary(output: Output) {
    varying = output.id;
    varyProblem = undefined;
    try {
      const run = await api.getRecordedRun(output.run_id, {
        exactBindings: true,
      });
      const workflow = await api.getWorkflow(run.workflow_id, {
        exactBindings: true,
      });
      const result = variationSourceFromRun(run, workflow);
      if (result.ok) await startVariations(result.source);
      else {
        source = undefined;
        varyProblem = {
          title: 'This output cannot be varied',
          detail: result.reason,
          recovery:
            'Generate again from the form above, which uses the current workflow.',
        };
      }
    } catch (failure) {
      varyProblem = toProblem(failure, 'Could not read the run to vary');
    } finally {
      varying = '';
    }
  }
</script>

<h2>Generate</h2>
{#if !latest}
  <p>
    Write the first spec version before generating: the prompt is built from it
    and every result is judged against it.
  </p>
  <Button onclick={editSpec}>Write the spec</Button>
{:else if problem}
  <ProblemDetails {problem} />
  <Button onclick={load}>Try again</Button>
{:else if !loaded}
  <p role="status">Loading workflows, templates and checkpoints…</p>
{:else if !loaded.workflows.length}
  <ProblemDetails
    problem={{
      title: 'The character-art pack is not available',
      detail: 'No workflow from the character-art pack was found.',
      recovery:
        'Check the pack under Workflows and Diagnostics, then reload this page.',
    }}
  />
{:else}
  {#key latest.version}
    <GuidedForm
      characterId={character.id}
      specVersion={latest}
      workflows={loaded.workflows}
      templates={loaded.templates}
      checkpoints={loaded.checkpoints}
      references={loaded.references}
      onRun={(run) => track({ kind: 'run', id: run.id })}
      onVariations={startVariations}
    />
  {/key}
  {#if loaded.moreReferences}<p>
      Only the first 200 references are offered here. Remove references you no
      longer use.
    </p>{/if}
  {#if varying}<p role="status">Reading the recorded run…</p>{/if}
  {#if varyProblem}<ProblemDetails problem={varyProblem} />{/if}
  {#if source || unsettledBatch}
    <Variations
      characterId={character.id}
      {source}
      onBatch={(batch) => track({ kind: 'batch', id: batch.id })}
    />
  {/if}
  <section aria-labelledby="results-heading">
    <h2 id="results-heading">Results</h2>
    <p>
      Images are shown only once ComfyUI has confirmed the run. Approving or
      rejecting records your decision against spec version {latest.version}; a
      model’s spec review is only an opinion.
    </p>
    {#each generations as generation (`${generation.kind}:${generation.id}`)}
      <Generations
        {generation}
        characterId={character.id}
        specVersion={latest.version}
        {decided}
        {vary}
      />
    {:else}
      <p>Nothing generated in this session yet.</p>
    {/each}
  </section>
{/if}
