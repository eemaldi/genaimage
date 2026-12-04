import { describe, expect, it } from 'vitest';
import type { components } from '../../lib/api/schema';
import { assessReadiness, type Checkpoints } from './readiness';

type Health = components['schemas']['HealthResponse'];
const healthy: Health = { self: 'ok', image_backend: 'ok', llm: 'ok' };
const installed: Checkpoints = { state: 'loaded', count: 2 };
const withStatus = (change: Record<string, string>) =>
  ({ ...healthy, ...change }) as Health;

describe('assessReadiness', () => {
  it('is ready only when every input is confirmed', () => {
    expect(assessReadiness(healthy, false, installed).state).toBe('ready');
  });

  it('is checking while health or checkpoints are loading', () => {
    expect(assessReadiness(null, false, { state: 'loading' }).state).toBe(
      'checking',
    );
    expect(assessReadiness(healthy, false, { state: 'loading' }).state).toBe(
      'checking',
    );
  });

  it.each([
    ['self', 'unavailable', '#/diagnostics'],
    ['image_backend', 'unavailable', '#/diagnostics'],
    ['image_backend', 'not_configured', '#/setup'],
    ['llm', 'unavailable', '#/diagnostics'],
    ['llm', 'not_configured', '#/settings'],
  ])('needs action when %s is %s', (field, status, href) => {
    const result = assessReadiness(
      withStatus({ [field]: status }),
      false,
      installed,
    );
    expect(result.state).toBe('action');
    expect(result.reasons.map((reason) => reason.href)).toContain(href);
  });

  it('needs action when no checkpoint is installed', () => {
    const result = assessReadiness(healthy, false, {
      state: 'loaded',
      count: 0,
    });
    expect(result.state).toBe('action');
    expect(result.reasons[0]).toMatchObject({ href: '#/models' });
  });

  it('lists every reason that needs action', () => {
    const result = assessReadiness(
      withStatus({ image_backend: 'unavailable', llm: 'not_configured' }),
      false,
      { state: 'failed' },
    );
    expect(result.reasons).toHaveLength(2);
  });

  it.each([
    ['an unknown service status', withStatus({ llm: 'unknown' }), installed],
    [
      'a status it does not recognise',
      withStatus({ self: 'degraded' }),
      installed,
    ],
    [
      'an unreadable checkpoint list',
      healthy,
      { state: 'failed' } as Checkpoints,
    ],
  ])('never reads %s as ready', (_name, health, checkpoints) => {
    expect(assessReadiness(health, false, checkpoints).state).toBe('unknown');
  });

  it('is unknown when health cannot be read', () => {
    expect(assessReadiness(null, true, installed).state).toBe('unknown');
  });
});
