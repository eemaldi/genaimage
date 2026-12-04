<script lang="ts">
  import { tick } from 'svelte';
  import { sections } from './shortcuts';

  let {
    section,
    path,
    onsamepage,
  }: {
    section: string | undefined;
    path: string;
    onsamepage: () => void;
  } = $props();

  const primary = sections.filter(({ group }) => group === 'primary');
  const more = sections.filter(({ group }) => group === 'more');
  let open = $state(false);
  let root: HTMLDivElement;
  let toggle: HTMLButtonElement;
  let current = $derived(more.find((item) => item.path === section));

  $effect(() => {
    void path;
    open = false;
  });

  function currentFor(itemPath: string) {
    if (section !== itemPath) return undefined;
    return path === itemPath ? 'page' : 'location';
  }

  function follow(event: MouseEvent, itemPath: string) {
    if (
      !event.ctrlKey &&
      !event.metaKey &&
      !event.shiftKey &&
      !event.altKey &&
      path === itemPath
    )
      onsamepage();
  }

  async function close(returnFocus: boolean) {
    open = false;
    if (returnFocus) {
      await tick();
      toggle.focus();
    }
  }

  function onKeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape' || !open || event.defaultPrevented) return;
    event.preventDefault();
    void close(true);
  }

  function onFocusout(event: FocusEvent) {
    if (
      open &&
      event.relatedTarget instanceof Node &&
      !root.contains(event.relatedTarget)
    )
      open = false;
  }

  function onWindowPointerdown(event: PointerEvent) {
    if (open && event.target instanceof Node && !root.contains(event.target))
      open = false;
  }
</script>

<svelte:window onpointerdown={onWindowPointerdown} />

<ul>
  {#each primary as item (item.path)}
    <li>
      <a
        href={`#${item.path}`}
        aria-current={currentFor(item.path)}
        onclick={(event) => follow(event, item.path)}>{item.label}</a
      >
    </li>
  {/each}
  <li class="more">
    <div
      role="presentation"
      bind:this={root}
      onkeydown={onKeydown}
      onfocusout={onFocusout}
    >
      <button
        type="button"
        class="more-toggle"
        class:active={Boolean(current)}
        bind:this={toggle}
        aria-expanded={open}
        aria-controls="more-navigation"
        onclick={() => (open = !open)}
        >More{#if current}<span class="more-current">: {current.label}</span
          >{/if}</button
      >
      {#if open}
        <ul id="more-navigation" aria-label="More pages">
          {#each more as item (item.path)}
            <li>
              <a
                href={`#${item.path}`}
                aria-current={currentFor(item.path)}
                onclick={(event) => {
                  follow(event, item.path);
                  void close(false);
                }}>{item.label}</a
              >
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  </li>
</ul>
