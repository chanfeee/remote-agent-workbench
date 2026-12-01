import { createServer, type ServerResponse } from 'node:http';

export const nativeIoText = {
  initial: 'Fixture conversation is ready.',
  partial: 'Streaming text while the SSH proxy is down.',
  activeCompletion: ' Turn completed after reconnection.',
  active: 'Streaming text while the SSH proxy is down. Turn completed after reconnection.',
  resumed: 'The existing fixture session still works.',
} as const;

export interface NativeIoModel {
  port: number;
  requestCount: () => number;
  activeRequestReceived: () => boolean;
  sendActiveDelta: () => void;
  finishActiveResponse: () => void;
  close: () => Promise<void>;
}

export async function startNativeIoModel(): Promise<NativeIoModel> {
  let requests = 0;
  let activeStarted = false;
  let releaseDelta = () => {};
  const delta = new Promise<void>((resolve) => {
    releaseDelta = resolve;
  });
  let releaseResponse = () => {};
  const responseGate = new Promise<void>((resolve) => {
    releaseResponse = resolve;
  });
  const server = createServer((request, response) => {
    if (request.method !== 'POST' || request.url !== '/v1/responses') {
      response.writeHead(404).end();
      return;
    }
    request.on('end', () => {
      const requestNumber = ++requests;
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
    const text =
      requestNumber === 1 ? nativeIoText.initial : requestNumber === 3 ? nativeIoText.resumed : nativeIoText.active;
    const parts = responseParts(requestNumber, text);
    if (requestNumber !== 2) {
      response.writeHead(200, { 'Content-Type': 'text/event-stream' });
      response.end(
        encode([
          { type: 'response.created', response: parts.created },
          { type: 'response.output_item.added', output_index: 0, item: parts.pending },
          { type: 'response.output_item.done', output_index: 0, item: parts.item },
          { type: 'response.completed', response: parts.completed },
        ]),
      );
      return;
    }

    activeStarted = true;
    await delta;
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
          delta: nativeIoText.partial,
        },
      ]),
    );
    await responseGate;
    if (response.destroyed) return;
    response.end(
      encode([
        {
          type: 'response.output_text.delta',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          delta: nativeIoText.activeCompletion,
        },
        {
          type: 'response.output_text.done',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          text,
        },
        {
          type: 'response.content_part.done',
          output_index: 0,
          content_index: 0,
          item_id: parts.item.id,
          part: { type: 'output_text', text, annotations: [] },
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
    sendActiveDelta: releaseDelta,
    finishActiveResponse: releaseResponse,
    close: async () => {
      releaseDelta();
      releaseResponse();
      if (!server.listening) return;
      const closed = new Promise<void>((resolve) => server.close(() => resolve()));
      server.closeAllConnections();
      await closed;
    },
  };
}

function responseParts(requestNumber: number, text: string) {
  const item = {
    id: `fixture_message_${requestNumber}`,
    type: 'message',
    role: 'assistant',
    status: 'completed',
    content: [{ type: 'output_text', text, annotations: [] }],
  };
  const completed = {
    id: `response_${requestNumber}`,
    object: 'response',
    status: 'completed',
    output: [item],
    usage: { input_tokens: 1, output_tokens: 1, total_tokens: 2, input_tokens_details: { cached_tokens: 0 } },
  };
  return {
    item,
    completed,
    created: { ...completed, status: 'in_progress', output: [] },
    pending: { ...item, status: 'in_progress', content: [] },
  };
}

function encode(events: unknown[]) {
  return events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join('');
}
