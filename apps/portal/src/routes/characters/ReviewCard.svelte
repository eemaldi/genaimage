<script lang="ts">
  import type { components } from '../../lib/api/schema';
  import { dateTime } from './problem';

  type Annotation = components['schemas']['OutputAnnotationResponse'];
  let {
    annotation,
    latestVersion,
  }: { annotation: Annotation; latestVersion?: number } = $props();
  let review = $derived(annotation.spec_review!);
  const verdicts = {
    met: 'Met',
    deviation: 'Deviation',
    unclear: 'Unclear',
  } as const;
</script>

<article
  class="review"
  aria-label={`Review against spec version ${review.spec_version}`}
>
  <h4>
    Review against spec version {review.spec_version}
    <span class="when"
      >{dateTime(annotation.created_at)} · {annotation.model}</span
    >
  </h4>
  <p class="opinion">
    <strong>Model opinion, not approval.</strong>
    {review.label}
  </p>
  {#if latestVersion !== undefined && review.spec_version < latestVersion}
    <p class="older" role="note">
      This review used an older spec version. The current spec is version {latestVersion}.
    </p>
  {/if}
  <p>{review.summary}</p>
  <table>
    <caption>Checklist</caption>
    <thead>
      <tr
        ><th scope="col">Element</th><th scope="col">Requirement</th><th
          scope="col">Verdict</th
        ><th scope="col">Note</th></tr
      >
    </thead>
    <tbody>
      {#each review.checklist as item (item.id)}
        <tr>
          <th scope="row">{item.id} <span>({item.category})</span></th>
          <td>{item.requirement}</td>
          <td class={item.verdict}>{verdicts[item.verdict]}</td>
          <td>{item.note}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  {#if review.dropped.length}
    <p>Dropped from the model’s answer:</p>
    <ul>
      {#each review.dropped as note, index (index)}<li>{note}</li>{/each}
    </ul>
  {/if}
</article>

<style>
  .review {
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    padding: var(--space-3);
    margin-block: var(--space-3);
  }
  .when {
    font-weight: normal;
    color: var(--muted);
    font-size: var(--text-small);
  }
  .older {
    border-inline-start: 0.25rem solid var(--danger);
    padding-inline-start: var(--space-3);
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
  .deviation {
    color: var(--danger);
    font-weight: var(--weight-strong);
  }
  th span {
    color: var(--muted);
    font-weight: normal;
  }
</style>
