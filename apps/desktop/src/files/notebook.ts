type Output = { kind: 'text'; text: string } | { kind: 'image'; src: string };
export interface NotebookCell {
  kind: 'markdown' | 'code' | 'raw';
  source: string;
  execution: number | null;
  outputs: Output[];
}

const record = (value: unknown): Record<string, unknown> =>
  value && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
const lines = (value: unknown): string =>
  typeof value === 'string'
    ? value
    : Array.isArray(value) && value.every((entry) => typeof entry === 'string')
      ? value.join('')
      : '';

function notebookOutput(value: unknown): Output[] {
  const output = record(value);
  if (output.output_type === 'stream') return [{ kind: 'text', text: lines(output.text) }];
  if (output.output_type === 'error') {
    const trace = Array.isArray(output.traceback) ? output.traceback.join('\n') : '';
    return [{ kind: 'text', text: trace || [lines(output.ename), lines(output.evalue)].filter(Boolean).join(': ') }];
  }
  if (output.output_type !== 'execute_result' && output.output_type !== 'display_data') return [];
  const data = record(output.data);
  for (const mime of ['image/png', 'image/jpeg']) {
    const base64 = lines(data[mime]).replace(/\s/g, '');
    if (base64.length % 4 === 0 && /^[A-Za-z0-9+/]+={0,2}$/.test(base64)) {
      return [{ kind: 'image', src: `data:${mime};base64,${base64}` }];
    }
  }
  const text = lines(data['text/plain']);
  return text ? [{ kind: 'text', text }] : [];
}

export function parseNotebook(source: string): NotebookCell[] {
  const notebook = record(JSON.parse(source));
  if (!Array.isArray(notebook.cells)) throw new Error('Expected a notebook with a cells array.');
  return notebook.cells.map((value) => {
    const cell = record(value);
    if (cell.cell_type !== 'markdown' && cell.cell_type !== 'code' && cell.cell_type !== 'raw')
      throw new Error('The notebook contains an unsupported cell type.');
    return {
      kind: cell.cell_type,
      source: lines(cell.source),
      execution: typeof cell.execution_count === 'number' ? cell.execution_count : null,
      outputs: cell.cell_type === 'code' && Array.isArray(cell.outputs) ? cell.outputs.flatMap(notebookOutput) : [],
    };
  });
}
