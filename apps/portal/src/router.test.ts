import { describe, expect, it } from 'vitest';
import { matchHash } from './router';
import Dashboard from './routes/dashboard/Page.svelte';
import Generate from './routes/generate/Page.svelte';
import Jobs from './routes/jobs/Page.svelte';
import Gallery from './routes/gallery/Page.svelte';
import Characters from './routes/characters/Page.svelte';
import CharacterDetail from './routes/characters/Detail.svelte';
import Assistant from './routes/assistant/Page.svelte';
import Diagnostics from './routes/diagnostics/Page.svelte';
import Models from './routes/models/Page.svelte';
import Settings from './routes/settings/Page.svelte';
import Workflows from './routes/workflows/Page.svelte';
import WorkflowDetail from './routes/workflows/Detail.svelte';
import RunDetail from './routes/runs/Detail.svelte';
import NotFound from './routes/not-found/Page.svelte';

describe('hash routing', () => {
  it('matches the default and exact paths with query state', () => {
    expect(matchHash('').component).toBe(Assistant);
    expect(matchHash('#/workflows').component).toBe(Workflows);
    const route = matchHash('#/generate?workflow=example%20one&tag=a&tag=b');
    expect(route.component).toBe(Generate);
    expect(route.query.get('workflow')).toBe('example one');
    expect(route.query.getAll('tag')).toEqual(['a', 'b']);
  });

  it.each([
    ['#/', Assistant],
    ['#/dashboard', Dashboard],
    ['#/generate', Generate],
    ['#/jobs', Jobs],
    ['#/gallery', Gallery],
    ['#/characters', Characters],
    ['#/workflows', Workflows],
    ['#/assistant', Assistant],
    ['#/diagnostics', Diagnostics],
    ['#/models', Models],
    ['#/settings', Settings],
  ])('registers %s', (hash, component) => {
    expect(matchHash(hash).component).toBe(component);
  });

  it('routes a character page and decodes its ID', () => {
    const route = matchHash('#/characters/char-1');
    expect(route.component).toBe(CharacterDetail);
    expect(route.params).toEqual({ id: 'char-1' });
    expect(matchHash('#/characters/a/b').component).not.toBe(CharacterDetail);
  });

  it('decodes detail parameters independently of query strings', () => {
    const workflow = matchHash('#/workflows/my%20workflow?tab=info');
    expect(workflow.component).toBe(WorkflowDetail);
    expect(workflow.params).toEqual({ id: 'my workflow' });
    expect(workflow.query.get('tab')).toBe('info');
    const run = matchHash('#/runs/a%2Fb');
    expect(run.component).toBe(RunDetail);
    expect(run.params.id).toBe('a/b');
  });

  it.each(['#/unknown', '#/runs/', '#/workflows/a/b', '#/runs/%xx'])(
    'returns not found for %s',
    (hash) => {
      expect(matchHash(hash).component).toBe(NotFound);
    },
  );
});
