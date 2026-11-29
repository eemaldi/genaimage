import { expect, test } from 'vitest';
import {
  diffSpecs,
  draftProblems,
  emptyDraft,
  derivedElementIds,
  sameSpec,
  toDraft,
  toSpec,
  type Spec,
} from './spec';

const base: Spec = {
  summary: 'A river pilot',
  elements: [
    {
      id: 'cloak',
      category: 'clothing',
      description: 'Crimson hooded cloak',
      requirement: 'mandatory',
    },
    {
      id: 'lantern',
      category: 'equipment',
      description: 'Brass lantern',
      requirement: 'flexible',
    },
  ],
  palette: [{ name: 'crimson', hex: '#aa0000', role: 'primary' }],
  views: ['front'],
};

test('a draft round-trips without trimming or adding fields', () => {
  expect(toSpec(toDraft(base))).toEqual(base);
  const draft = toDraft({ summary: ' padded ' });
  expect(toSpec(draft)).toEqual({
    summary: ' padded ',
    elements: [],
    palette: [],
    views: [],
  });
});

test('diffs by element ID and colour name, not position', () => {
  const after: Spec = {
    ...base,
    summary: 'A river pilot, older',
    elements: [
      { ...base.elements![1] },
      { ...base.elements![0], requirement: 'flexible' },
      {
        id: 'boots',
        category: 'clothing',
        description: 'Mud boots',
        requirement: 'mandatory',
      },
    ],
    palette: [{ name: 'bone', hex: '#eeeedd' }],
    views: ['front', 'side'],
    style_notes: 'Muted',
  };
  const changes = diffSpecs(base, after).map(
    ({ area, kind, label }) => `${area}:${kind}:${label}`,
  );
  expect(changes).toEqual([
    'summary:changed:Summary',
    'element:changed:Crimson hooded cloak (cloak)',
    'element:added:Mud boots (boots)',
    'palette:added:bone',
    'palette:removed:crimson',
    'views:changed:Views',
    'style_notes:changed:Style notes',
  ]);
  expect(sameSpec(base, structuredClone(base))).toBe(true);
});

test('reports the first problems the server would also reject', () => {
  const draft = emptyDraft();
  draft.elements.push(
    {
      id: 'Bad ID',
      category: 'other',
      description: '',
      requirement: 'mandatory',
    },
    { id: 'ok', category: 'other', description: 'x', requirement: 'mandatory' },
    { id: 'ok', category: 'other', description: 'x', requirement: 'mandatory' },
  );
  draft.palette.push({ name: '', hex: 'red', role: '' });
  expect(draftProblems(draft)).toEqual({
    summary: 'Enter a summary.',
    'element.0.id':
      'Use 1 to 48 lowercase letters, digits, hyphens or underscores, starting with a letter or digit.',
    'element.0.description': 'Describe this element.',
    'element.2.id': 'This ID is used by another element.',
    'palette.0.name': 'Name this colour.',
    'palette.0.hex': 'Use a colour such as #aa3322.',
  });
});

test('derives unique, stable, valid element IDs', () => {
  const draft = toDraft(base);
  const element = (
    category: 'clothing' | 'other',
    description: string,
    fixed = false,
  ) => ({
    id: '',
    category,
    description,
    requirement: 'flexible' as const,
    fixed,
  });
  draft.elements = [
    {
      ...element('clothing', 'Crimson hooded coat', true),
      id: 'clothing-crimson-hooded-coat',
    },
    element('clothing', 'Crimson hooded coat!'),
    element('clothing', 'Crimson hooded coat?'),
    element('other', ''),
    element('other', 'Ünïcode ☃ tøken ' + 'long '.repeat(30)),
  ];
  const ids = derivedElementIds(draft.elements);
  expect(ids.slice(0, 4)).toEqual([
    'clothing-crimson-hooded-coat',
    'clothing-crimson-hooded-coat-2',
    'clothing-crimson-hooded-coat-3',
    'other',
  ]);
  expect(new Set(ids).size).toBe(ids.length);
  for (const id of ids) expect(id).toMatch(/^[a-z0-9][a-z0-9_-]{0,47}$/);
  // Changing a description never moves a fixed ID.
  draft.elements[0].description = 'Something else';
  expect(derivedElementIds(draft.elements)[0]).toBe(
    'clothing-crimson-hooded-coat',
  );
});

test('labels diff entries with the description and the ID', () => {
  const spec = (description: string) => ({
    ...base,
    elements: [
      {
        id: 'hat',
        category: 'clothing' as const,
        description,
        requirement: 'mandatory' as const,
      },
    ],
  });
  const [added] = diffSpecs({ ...base, elements: [] }, spec('A tall hat'));
  expect(added.label).toBe('A tall hat (hat)');
});
