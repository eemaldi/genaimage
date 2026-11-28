import { expect, test } from 'vitest';
import {
  diffSpecs,
  draftProblems,
  emptyDraft,
  nextElementId,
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
    'element:changed:cloak',
    'element:added:boots',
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
      'Use 1 to 48 lowercase letters, digits, hyphens or underscores.',
    'element.0.description': 'Describe this element.',
    'element.2.id': 'This ID is used by another element.',
    'palette.0.name': 'Name this colour.',
    'palette.0.hex': 'Use a colour such as #aa3322.',
  });
});

test('suggests an unused element ID', () => {
  const draft = toDraft(base);
  draft.elements.push({
    id: 'clothing-1',
    category: 'clothing',
    description: 'x',
    requirement: 'flexible',
  });
  expect(nextElementId(draft, 'clothing')).toBe('clothing-2');
});
