<script lang="ts">
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Select from '../../lib/ui/Select.svelte';
  import type { InstalledCheckpoints } from './checkpoints';

  let {
    id,
    label,
    hint,
    error,
    required,
    value,
    installed,
    problem,
    retry,
    change,
  }: {
    id: string;
    label: string;
    hint: string;
    error?: string;
    required: boolean;
    value?: string;
    installed?: InstalledCheckpoints;
    problem?: Problem;
    retry: () => void;
    change: (value?: string) => void;
  } = $props();

  const missing = $derived(
    installed && value && !installed.names.includes(value) ? value : undefined,
  );
  const profiles = $derived(
    installed && value ? (installed.profiles[value] ?? []) : [],
  );
</script>

{#if problem}
  <ProblemDetails {problem} />
  <Button onclick={retry}>Try again</Button>
{:else if !installed}
  <p role="status">Loading the installed checkpoints…</p>
{:else}
  <Select
    {id}
    {label}
    {hint}
    {error}
    {required}
    options={[
      { value: '', label: 'Choose an installed checkpoint' },
      ...(missing
        ? [{ value: missing, label: `${missing} (not installed)` }]
        : []),
      ...installed.names.map((name) => ({ value: name, label: name })),
    ]}
    bind:value={() => value ?? '', (next) => change(next || undefined)}
  />
  {#if !installed.names.length}
    <p>ComfyUI reports no checkpoints. {installed.refreshNote}</p>
  {:else if value && !missing}
    {#if profiles.length}
      <p>
        Matching checkpoint profile:
        {#each profiles as profile, index (`${profile.pack}/${profile.id}`)}{index
            ? ', '
            : ''}<strong>{profile.label}</strong>
          (<code>{profile.pack}/{profile.id}</code>){/each}. This form does not
        apply it; every value submitted is shown on review.
      </p>
    {:else}
      <p>No checkpoint profile lists this exact checkpoint.</p>
    {/if}
  {/if}
{/if}
