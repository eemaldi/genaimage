import { expect, it } from 'vitest';
import type { components } from '../api/schema';
import { healthToDisabledReason, healthWarning } from './model';

type Health = components['schemas']['HealthResponse'];

const health = (vision: 'ok' | 'unknown' | 'unavailable'): Health =>
  ({
    self: 'ok',
    image_backend: 'ok',
    llm: 'ok',
    llm_text: { status: 'ok', model: 'text' },
    llm_vision: { status: vision, model: 'looker', reason: 'not reported' },
  }) as Health;

it('may try an unknown vision role but says it is unconfirmed', () => {
  expect(healthToDisabledReason(health('unknown'))).toBeUndefined();
  expect(healthWarning(health('unknown'))).toBe('not reported');
});

it('still disables an unavailable vision role and does not warn for ok', () => {
  expect(healthToDisabledReason(health('unavailable'))).toMatch(
    /unavailable: not reported/,
  );
  expect(healthWarning(health('ok'))).toBeUndefined();
  expect(healthWarning(health('unavailable'))).toBeUndefined();
});
