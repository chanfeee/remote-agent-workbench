import { expect, it } from 'vitest';
import { expandPrompt } from './customPrompts';
const prompt = (body: string) => ({ name: 'inspect', description: '', hint: '', body });
it('expands named, positional and literal dollars without executing arguments', () => {
  expect(expandPrompt(prompt('$FILE · $1 · $2 · $$FILE · $ARGUMENTS'), 'FILE="a b" "$(id)"')).toBe(
    'a b · FILE=a b · $(id) · $FILE · FILE="a b" "$(id)"',
  );
});
it('keeps an invalid custom prompt from running with missing arguments', () => {
  expect(() => expandPrompt(prompt('$FILE'), 'OTHER=x')).toThrow('FILE');
  expect(() => expandPrompt(prompt('$1'), '"abc')).toThrow('quoted');
});
