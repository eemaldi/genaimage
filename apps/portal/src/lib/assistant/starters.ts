export const starters = [
  {
    id: 'character-art',
    label: 'Create character art',
    text: 'Help me create character art. The character is ',
  },
  {
    id: 'from-prompt',
    label: 'Generate from a prompt',
    text: 'Help me generate an image from this prompt: ',
  },
] as const;

export function withStarter(draft: string, text: string) {
  return draft.trim() ? `${draft.trimEnd()}\n${text}` : text;
}
