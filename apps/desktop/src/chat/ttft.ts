declare global {
  var __RAW_TTFT_TRACE__: boolean | undefined;
}

type Phase = 'send_entry' | 'open_complete' | 'settings_complete' | 'invoke_receipt' | 'first_assistant_batch';
export type TtftTrace = { start: number; turn?: string };

export function startTtft(): TtftTrace | undefined {
  if (!globalThis.__RAW_TTFT_TRACE__) return;
  const start = performance.now();
  performance.mark('raw.ttft.send_entry', { startTime: start });
  return { start };
}

export function markTtft(trace: TtftTrace | undefined, phase: Exclude<Phase, 'send_entry'>) {
  if (!trace) return;
  const end = performance.now();
  performance.mark(`raw.ttft.${phase}`, { startTime: end });
  performance.measure(`raw.ttft.to_${phase}`, { start: trace.start, end });
}
