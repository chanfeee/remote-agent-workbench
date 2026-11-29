import { ErrorText as ControlErrorText } from '../ui/controls';
import { useDialog } from '../ui/useDialog';
import { displayText, translate, useI18n, type LocalizableText } from '.';

export function useLocalizedDialog() {
  const { locale } = useI18n();
  return useDialog({ translate: (text) => translate(locale, text) });
}

export function ErrorText({ message }: { message: LocalizableText | null | undefined }) {
  const { locale } = useI18n();
  return <ControlErrorText message={message && displayText(locale, message)} />;
}
