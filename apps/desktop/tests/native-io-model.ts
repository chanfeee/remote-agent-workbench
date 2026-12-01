import { createServer, type ServerResponse } from 'node:http';

export const nativeIoText = {
  initial: 'Fixture conversation is ready.',
  partial: 'Streaming text while the SSH proxy is down.',
  activeCompletion: ' Turn completed after reconnection.',
  active: 'Streaming text while the SSH proxy is down. Turn completed after reconnection.',
  manualPartial: 'Reading a marker while the session is manually disconnected.',
  manualFinal: 'The fixture marker was read once.',
  manualRejected: 'The fixture command did not return a marker result.',
  manualMarker: 'manual-session-marker-4b7e21',
  resumed: 'The existing fixture session still works.',
} as const;

export interface NativeIoModel {
  port: number;
  requestCount: () => number;
  activeRequestReceived: () => boolean;
  sendActiveDelta: () => void;
  finishActiveResponse: () => void;
  manualRequestReceived: () => boolean;
  sendManualCall: () => void;
  manualToolOutputOccurrences: () => number;
  close: () => Promise<void>;
}

function gate() {
  let release = () => {};
  const wait = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { wait, release };
}

function responseGate() {
  return { delta: gate(), finish: gate() };
}

export async function startNativeIoModel(workspace: string): Promise<NativeIoModel> {
  let requests = 0;
  let activeStarted = false;
  let manualStarted = false;
  let manualToolOutputCount = 0;
  const activeGate = responseGate();
  const manualCall = gate();
  const maxRequestBytes = 4 * 1024 * 1024;

  const server = createServer((request, response) => {
    if (request.method !== 'POST' || request.url !== '/v1/responses') {
      response.writeHead(404).end();
      return;
    }
    let bodyBytes = 0;
    let oversized = false;
    const chunks: Buffer[] = [];
    request.on('data', (chunk: Buffer | string) => {
      if (oversized) return;
      const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      bodyBytes += bytes.length;
      if (bodyBytes > maxRequestBytes) {
        oversized = true;
        response.writeHead(413).end();
        request.destroy();
        return;
      }
      chunks.push(bytes);
    });
    request.on('end', () => {
      if (oversized) return;
      const raw = Buffer.concat(chunks).toString('utf8');
      try {
        JSON.parse(raw);
      } catch {
        response.writeHead(400).end();
        return;
      }
      const requestNumber = ++requests;
      if (requestNumber >= 4) {
        manualToolOutputCount = Math.max(manualToolOutputCount, countOccurrences(raw, nativeIoText.manualMarker));
      }
      void respond(requestNumber, response).catch(() => response.destroy());
    });
    request.resume();
  });
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const address = server.address();
  if (!address || typeof address === 'string') throw new Error('Loopback model port unavailable');

  async function respond(requestNumber: number, response: ServerResponse) {
    if (requestNumber === 2) {
      activeStarted = true;
      await streamResponse(
        response,
        responseParts(requestNumber, nativeIoText.active),
        nativeIoText.partial,
        nativeIoText.activeCompletion,
        activeGate,
      );
      return;
    }
    if (requestNumber === 3) {
      manualStarted = true;
      await manualCall.wait;
      if (!response.destroyed) writeManualToolResponse(response, workspace, requestNumber);
      return;
    }
    if (requestNumber === 4) {
      const text = manualToolOutputCount === 1 ? nativeIoText.manualFinal : nativeIoText.manualRejected;
      writeMessageResponse(response, responseParts(requestNumber, text));
      return;
    }
    const text = requestNumber === 1 ? nativeIoText.initial : nativeIoText.resumed;
    writeMessageResponse(response, responseParts(requestNumber, text));
  }

  async function streamResponse(
    response: ServerResponse,
    parts: ReturnType<typeof responseParts>,
    partialText: string,
    completionText: string,
    gates: ReturnType<typeof responseGate>,
  ) {
    await gates.delta.wait;
    if (response.destroyed) return;
    response.writeHead(200, { 'Content-Type': 'text/event-stream' });
    response.write(
      encode([
        { type: 'response.created', response: parts.created },
        { type: 'response.output_item.added', output_index: 0, item: parts.pending },
        {
          type: 'response.content_part.added',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          part: { type: 'output_text', text: '', annotations: [] },
        },
        {
          type: 'response.output_text.delta',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          delta: partialText,
        },
      ]),
    );
    await gates.finish.wait;
    if (response.destroyed) return;
    response.end(
      encode([
        {
          type: 'response.output_text.delta',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          delta: completionText,
        },
        {
          type: 'response.output_text.done',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          text: parts.text,
        },
        {
          type: 'response.content_part.done',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          part: { type: 'output_text', text: parts.text, annotations: [] },
        },
        { type: 'response.output_item.done', output_index: 0, item: parts.item },
        { type: 'response.completed', response: parts.completed },
      ]),
    );
  }

  return {
    port: address.port,
    requestCount: () => requests,
    activeRequestReceived: () => activeStarted,
    sendActiveDelta: activeGate.delta.release,
    finishActiveResponse: activeGate.finish.release,
    manualRequestReceived: () => manualStarted,
    sendManualCall: manualCall.release,
    manualToolOutputOccurrences: () => manualToolOutputCount,
    close: async () => {
      activeGate.delta.release();
      activeGate.finish.release();
      manualCall.release();
      if (!server.listening) return;
      const closed = new Promise<void>((resolve) => server.close(() => resolve()));
      server.closeAllConnections();
      await closed;
    },
  };
}

function writeMessageResponse(response: ServerResponse, parts: ReturnType<typeof responseParts>) {
  response.writeHead(200, { 'Content-Type': 'text/event-stream' });
  response.end(
    encode([
      { type: 'response.created', response: parts.created },
      { type: 'response.output_item.added', output_index: 0, item: parts.pending },
      { type: 'response.output_item.done', output_index: 0, item: parts.item },
      { type: 'response.completed', response: parts.completed },
    ]),
  );
}

function writeManualToolResponse(response: ServerResponse, workspace: string, requestNumber: number) {
  const message = messageItem(requestNumber, nativeIoText.manualPartial);
  const call = {
    id: `fixture_manual_exec_item_${requestNumber}`,
    call_id: `fixture_manual_exec_call_${requestNumber}`,
    type: 'function_call',
    name: 'exec_command',
    arguments: JSON.stringify({ cmd: 'cat manual-disconnect-marker.txt', workdir: workspace, yield_time_ms: 10000 }),
    status: 'completed',
  };
  const parts = responseEnvelope(requestNumber, [message, call]);
  response.writeHead(200, { 'Content-Type': 'text/event-stream' });
  response.end(
    encode([
      { type: 'response.created', response: parts.created },
      { type: 'response.output_item.added', output_index: 0, item: { ...message, status: 'in_progress', content: [] } },
      {
        type: 'response.content_part.added',
        output_index: 0,
        content_index: 0,
        item_id: message.id,
        part: { type: 'output_text', text: '', annotations: [] },
      },
      {
        type: 'response.output_text.delta',
        output_index: 0,
        content_index: 0,
        item_id: message.id,
        delta: nativeIoText.manualPartial,
      },
      {
        type: 'response.output_text.done',
        output_index: 0,
        content_index: 0,
        item_id: message.id,
        text: nativeIoText.manualPartial,
      },
      {
        type: 'response.content_part.done',
        output_index: 0,
        content_index: 0,
        item_id: message.id,
        part: { type: 'output_text', text: nativeIoText.manualPartial, annotations: [] },
      },
      { type: 'response.output_item.done', output_index: 0, item: message },
      { type: 'response.output_item.added', output_index: 1, item: { ...call, status: 'in_progress' } },
      { type: 'response.output_item.done', output_index: 1, item: call },
      { type: 'response.completed', response: parts.completed },
    ]),
  );
}

function responseParts(requestNumber: number, text: string) {
  const item = messageItem(requestNumber, text);
  const response = responseEnvelope(requestNumber, [item]);
  return {
    item,
    text,
    completed: response.completed,
    created: response.created,
    pending: { ...item, status: 'in_progress', content: [] },
  };
}

function messageItem(requestNumber: number, text: string) {
  return {
    id: `fixture_message_${requestNumber}`,
    type: 'message',
    role: 'assistant',
    status: 'completed',
    content: [{ type: 'output_text', text, annotations: [] }],
  };
}

function responseEnvelope(requestNumber: number, output: unknown[]) {
  const completed = {
    id: `response_${requestNumber}`,
    object: 'response',
    status: 'completed',
    output,
    usage: { input_tokens: 1, output_tokens: 1, total_tokens: 2, input_tokens_details: { cached_tokens: 0 } },
  };
  return {
    completed,
    created: { ...completed, status: 'in_progress', output: [] },
  };
}

function countOccurrences(value: string, needle: string) {
  let count = 0;
  let offset = 0;
  while (true) {
    const index = value.indexOf(needle, offset);
    if (index < 0) return count;
    count++;
    offset = index + needle.length;
  }
}

function encode(events: unknown[]) {
  return events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join('');
}
