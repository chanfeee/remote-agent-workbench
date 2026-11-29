import { useRef, useState } from 'react';
import { Modal } from './controls';
type PromptText = string | (() => string);
interface Prompt {
  title: PromptText;
  message?: PromptText;
  input?: { label: string; value?: string };
  choices: string[];
  cancelLabel?: string;
}
export type Ask = (prompt: Prompt) => Promise<string | null>;
export function useDialog({
  translate = (text) => text,
}: {
  translate?: (text: string) => string;
} = {}) {
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [value, setValue] = useState('');
  const resolve = useRef<((answer: string | null) => void) | null>(null);
  const ask: Ask = (prompt) =>
    new Promise<string | null>((done) => {
      resolve.current?.(null);
      resolve.current = done;
      setValue(prompt.input?.value ?? '');
      setPrompt(prompt);
    });
  const finish = (answer: string | null) => {
    resolve.current?.(answer);
    resolve.current = null;
    setPrompt(null);
  };
  const display = (text: PromptText) => (typeof text === 'string' ? translate(text) : text());
  const dialog = prompt && (
    <Modal
      title={display(prompt.title)}
      description={prompt.message === undefined ? undefined : display(prompt.message)}
      closeLabel={translate('Close')}
      onClose={() => finish(null)}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          finish(prompt.input ? value : prompt.choices[0]);
        }}
      >
        {prompt.input && (
          <label className="field">
            <span>{translate(prompt.input.label)}</span>
            <input autoFocus required value={value} onChange={(event) => setValue(event.target.value)} />
          </label>
        )}
        <div className="actions">
          <button type="button" onClick={() => finish(null)}>
            {translate(prompt.cancelLabel ?? 'Cancel')}
          </button>
          {prompt.choices.map((choice, index) => (
            <button
              type="button"
              className={index === 0 ? 'primary' : ''}
              key={choice}
              onClick={() => finish(prompt.input ? value : choice)}
            >
              {translate(choice)}
            </button>
          ))}
        </div>
      </form>
    </Modal>
  );
  return { ask, dialog };
}
