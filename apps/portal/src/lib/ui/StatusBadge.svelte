<script lang="ts" module>
  export type Tone = 'success' | 'warning' | 'danger' | 'info' | 'neutral';

  export const toneIcons: Record<Tone, string> = {
    success: '✓',
    warning: '!',
    danger: '✕',
    info: 'i',
    neutral: '–',
  };
</script>

<script lang="ts">
  let { tone, label, icon }: { tone: Tone; label: string; icon?: string } =
    $props();
</script>

<span class="ui-badge" data-tone={tone}
  ><span aria-hidden="true">{icon ?? toneIcons[tone]}</span>{label}</span
>
