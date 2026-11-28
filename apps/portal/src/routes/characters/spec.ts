import type { components } from '../../lib/api/schema';

type Schemas = components['schemas'];
export type Spec = Schemas['CharacterSpec'];
export type SpecElement = Schemas['SpecElement'];
export type PaletteEntry = Schemas['PaletteEntry'];
export type View = Schemas['CharacterView'];
export type Category = Schemas['SpecElementCategory'];
export type Requirement = Schemas['SpecRequirement'];

export const categories: readonly Category[] = [
  'silhouette',
  'proportions',
  'anatomy',
  'clothing',
  'equipment',
  'materials',
  'colour',
  'other',
];
export const requirements: readonly { value: Requirement; label: string }[] = [
  { value: 'mandatory', label: 'Mandatory: must appear' },
  { value: 'flexible', label: 'Flexible: may vary' },
  { value: 'unspecified', label: 'Unspecified: not checked' },
];
export const views: readonly { value: View; label: string }[] = [
  { value: 'front', label: 'Front' },
  { value: 'side', label: 'Side' },
  { value: 'back', label: 'Back' },
  { value: 'three_quarter', label: 'Three-quarter' },
];

export const requirementLabel = (value: Requirement) =>
  requirements.find((item) => item.value === value)?.label.split(':')[0] ??
  value;
export const viewLabel = (value: View) =>
  views.find((item) => item.value === value)?.label ?? value;

export type Draft = {
  summary: string;
  elements: SpecElement[];
  palette: { name: string; hex: string; role: string }[];
  views: View[];
  style_notes: string;
};

export const emptyDraft = (): Draft => ({
  summary: '',
  elements: [],
  palette: [],
  views: [],
  style_notes: '',
});

export function toDraft(spec: Spec): Draft {
  return {
    summary: spec.summary,
    elements: (spec.elements ?? []).map((element) => ({ ...element })),
    palette: (spec.palette ?? []).map((entry) => ({
      name: entry.name,
      hex: entry.hex ?? '',
      role: entry.role ?? '',
    })),
    views: [...(spec.views ?? [])],
    style_notes: spec.style_notes ?? '',
  };
}

/** The exact text the user typed. Empty optional fields are left out, never trimmed. */
export function toSpec(draft: Draft): Spec {
  return {
    summary: draft.summary,
    elements: draft.elements.map((element) => ({ ...element })),
    palette: draft.palette.map((entry) => ({
      name: entry.name,
      ...(entry.hex ? { hex: entry.hex } : {}),
      ...(entry.role ? { role: entry.role } : {}),
    })),
    views: [...draft.views],
    ...(draft.style_notes ? { style_notes: draft.style_notes } : {}),
  };
}

export function sameSpec(left: Spec, right: Spec): boolean {
  return diffSpecs(left, right).length === 0;
}

const slug = /^[a-z0-9_-]{1,48}$/;
const hex = /^#[0-9a-fA-F]{6}$/;
const bytes = (text: string) => new TextEncoder().encode(text).length;

export type Problems = Record<string, string>;

/** Early, friendly checks. The server stays the authority and rejects the whole spec. */
export function draftProblems(draft: Draft): Problems {
  const found: Problems = {};
  if (!draft.summary.trim()) found.summary = 'Enter a summary.';
  else if (bytes(draft.summary) > 2000)
    found.summary = 'Keep the summary within 2,000 bytes.';
  if (bytes(draft.style_notes) > 4000)
    found.style_notes = 'Keep the notes within 4,000 bytes.';
  if (draft.elements.length > 64) found.elements = 'Use at most 64 elements.';
  if (draft.palette.length > 32) found.palette = 'Use at most 32 colours.';
  const seen = new Set<string>();
  draft.elements.forEach((element, index) => {
    if (!slug.test(element.id))
      found[`element.${index}.id`] =
        'Use 1 to 48 lowercase letters, digits, hyphens or underscores.';
    else if (seen.has(element.id))
      found[`element.${index}.id`] = 'This ID is used by another element.';
    seen.add(element.id);
    if (!element.description.trim())
      found[`element.${index}.description`] = 'Describe this element.';
    else if (bytes(element.description) > 1000)
      found[`element.${index}.description`] =
        'Keep the description within 1,000 bytes.';
  });
  draft.palette.forEach((entry, index) => {
    if (!entry.name.trim())
      found[`palette.${index}.name`] = 'Name this colour.';
    else if (bytes(entry.name) > 64 || /[\r\n]/.test(entry.name))
      found[`palette.${index}.name`] = 'Use one line of at most 64 bytes.';
    if (entry.hex && !hex.test(entry.hex))
      found[`palette.${index}.hex`] = 'Use a colour such as #aa3322.';
    if (bytes(entry.role) > 64 || /[\r\n]/.test(entry.role))
      found[`palette.${index}.role`] = 'Use one line of at most 64 bytes.';
  });
  return found;
}

export function nextElementId(draft: Draft, category: Category): string {
  const taken = new Set(draft.elements.map(({ id }) => id));
  for (let n = 1; ; n++) {
    const id = `${category}-${n}`;
    if (!taken.has(id)) return id;
  }
}

export type Change = {
  area: 'summary' | 'element' | 'palette' | 'views' | 'style_notes';
  kind: 'added' | 'removed' | 'changed';
  label: string;
  before?: string;
  after?: string;
};

const describeElement = (element: SpecElement) =>
  `${requirementLabel(element.requirement)} · ${element.category} · ${element.description}`;
const describeColour = (entry: PaletteEntry) =>
  [entry.hex, entry.role].filter(Boolean).join(' · ') || 'no colour value';

/** A readable difference by element ID and colour name, never by position. */
export function diffSpecs(before: Spec, after: Spec): Change[] {
  const changes: Change[] = [];
  if (before.summary !== after.summary)
    changes.push({
      area: 'summary',
      kind: 'changed',
      label: 'Summary',
      before: before.summary,
      after: after.summary,
    });
  const oldElements = new Map((before.elements ?? []).map((e) => [e.id, e]));
  const newElements = new Map((after.elements ?? []).map((e) => [e.id, e]));
  for (const [id, element] of newElements) {
    const old = oldElements.get(id);
    if (!old)
      changes.push({
        area: 'element',
        kind: 'added',
        label: id,
        after: describeElement(element),
      });
    else if (describeElement(old) !== describeElement(element))
      changes.push({
        area: 'element',
        kind: 'changed',
        label: id,
        before: describeElement(old),
        after: describeElement(element),
      });
  }
  for (const [id, element] of oldElements)
    if (!newElements.has(id))
      changes.push({
        area: 'element',
        kind: 'removed',
        label: id,
        before: describeElement(element),
      });
  const oldColours = new Map((before.palette ?? []).map((e) => [e.name, e]));
  const newColours = new Map((after.palette ?? []).map((e) => [e.name, e]));
  for (const [name, entry] of newColours) {
    const old = oldColours.get(name);
    if (!old)
      changes.push({
        area: 'palette',
        kind: 'added',
        label: name,
        after: describeColour(entry),
      });
    else if (describeColour(old) !== describeColour(entry))
      changes.push({
        area: 'palette',
        kind: 'changed',
        label: name,
        before: describeColour(old),
        after: describeColour(entry),
      });
  }
  for (const [name, entry] of oldColours)
    if (!newColours.has(name))
      changes.push({
        area: 'palette',
        kind: 'removed',
        label: name,
        before: describeColour(entry),
      });
  const oldViews = (before.views ?? []).map(viewLabel).join(', ') || 'none';
  const newViews = (after.views ?? []).map(viewLabel).join(', ') || 'none';
  const sortedViews = (spec: Spec) => [...(spec.views ?? [])].sort().join();
  if (sortedViews(before) !== sortedViews(after))
    changes.push({
      area: 'views',
      kind: 'changed',
      label: 'Views',
      before: oldViews,
      after: newViews,
    });
  if ((before.style_notes ?? '') !== (after.style_notes ?? ''))
    changes.push({
      area: 'style_notes',
      kind: 'changed',
      label: 'Style notes',
      before: before.style_notes ?? '',
      after: after.style_notes ?? '',
    });
  return changes;
}
