import { beforeEach, expect, test } from 'vitest';
import { createKeys } from './keys';

beforeEach(() => sessionStorage.clear());

test('a retry after a reload reuses the key for the same body only', () => {
  const first = createKeys('c:decision:o1');
  const key = first.next('{"a":1}');
  const reloaded = createKeys('c:decision:o1');
  expect(reloaded.next('{"a":1}')).toBe(key);
  expect(reloaded.next('{"a":2}')).not.toBe(key);
});

test('settling forgets the key, and scopes never share one', () => {
  const keys = createKeys('c:spec');
  const key = keys.next('body');
  expect(createKeys('c:other').next('body')).not.toBe(key);
  keys.settle();
  expect(createKeys('c:spec').next('body')).not.toBe(key);
});
