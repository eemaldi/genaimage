import { expect, it } from 'vitest';
import { explainError } from './errors';

it.each([
  'This model’s maximum context length is 4096 tokens',
  'the request exceeds the available context size',
  'prompt is too long: 6000 tokens',
])('explains a context-window failure: %s', (raw) => {
  const explained = explainError(raw);
  expect(explained.text).toMatch(/context window/);
  expect(explained.raw).toBe(raw);
});

it('leaves other failures as the server wrote them', () => {
  expect(explainError('The provider is unreachable.')).toEqual({
    text: 'The provider is unreachable.',
  });
});

it('shows the server’s own context-window message as written', () => {
  const raw =
    'The request for model ‘assistant’ needs about 5600 tokens but its context window is 4096. Nothing was sent, because the server would silently truncate it. Set `llm.context_window` to a larger value.';
  expect(explainError(raw)).toEqual({ text: raw });
});
