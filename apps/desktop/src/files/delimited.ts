export function parseDelimited(source: string, separator: ',' | '\t'): string[][] {
  const text = source.replace(/^\uFEFF/, '');
  const rows: string[][] = [];
  let row: string[] = [];
  let index = 0;
  const newline = (char: string) => char === '\n' || char === '\r';
  while (index < text.length) {
    let field = '';
    if (text[index] === '"') {
      let closed = false;
      for (index++; index < text.length; index++) {
        const char = text[index];
        if (char !== '"') field += char;
        else if (text[index + 1] === '"') {
          field += '"';
          index++;
        } else {
          index++;
          closed = true;
          break;
        }
      }
      if (!closed) throw new Error('The file ends in a quoted field.');
    } else {
      const start = index;
      while (index < text.length && text[index] !== separator && !newline(text[index])) index++;
      field = text.slice(start, index);
      if (field.includes('"')) throw new Error('A quote appears in an unquoted field.');
    }
    row.push(field);
    if (text[index] === separator) {
      index++;
      if (index === text.length) rows.push([...row, '']);
    } else if (index === text.length || newline(text[index])) {
      rows.push(row);
      row = [];
      index += text[index] === '\r' && text[index + 1] === '\n' ? 2 : 1;
    } else throw new Error('Expected a delimiter or line break after a quoted field.');
  }
  return rows;
}
