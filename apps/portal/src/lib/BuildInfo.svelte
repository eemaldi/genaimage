<script lang="ts">
  import { onMount } from 'svelte';
  import { loadBuildInfo, UPDATE_DOCS_URL, type BuildInfo } from './build-info';

  let { refresh = false }: { refresh?: boolean } = $props();
  let build = $state<BuildInfo | null>();

  onMount(() => {
    let mounted = true;
    void loadBuildInfo(refresh).then((value) => {
      if (mounted) build = value;
    });
    return () => {
      mounted = false;
    };
  });

  const shortCommit = (commit: string) =>
    commit === 'unknown' ? commit : commit.slice(0, 7);
</script>

<p class="build-info text-small text-muted">
  {#if build}
    GenAImage {build.version} · commit
    <code title={build.commit}>{shortCommit(build.commit)}</code> · commit date {build.commit_date}
  {:else if build === null}
    Build information unavailable
  {:else}
    Loading build information…
  {/if}
  ·
  <a href={UPDATE_DOCS_URL} target="_blank" rel="noopener noreferrer"
    >How to update</a
  >
</p>
{#if build?.commit === 'unknown'}
  <p class="build-info text-small text-muted">
    Built without a commit. Rebuild with scripts/compose-up.sh (see How to
    update).
  </p>
{/if}
