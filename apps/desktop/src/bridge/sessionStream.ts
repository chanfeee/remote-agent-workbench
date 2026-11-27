import type { SessionDelivery, SessionStreamOpening } from './types';

type Position = { streamId: string; epoch: string; appliedThrough: string };
type SendPosition = (position: Position) => Promise<void>;
type Delivery = (event: SessionDelivery) => void | Promise<void>;

interface Stream {
  id: string;
  epoch: string;
  applied: bigint;
  chain: Promise<void>;
  acking: boolean;
  recovering: boolean;
}

export class SessionStreams {
  private streams = new Map<string, Stream>();

  current(session: string) {
    return this.streams.get(session);
  }

  register(session: string, opening: SessionStreamOpening) {
    const current = this.current(session);
    if (current?.id === opening.stream_id && current.epoch === opening.epoch) return;
    this.streams.set(session, {
      id: opening.stream_id,
      epoch: opening.epoch,
      applied: BigInt(opening.checkpoint_seq),
      chain: Promise.resolve(),
      acking: false,
      recovering: false,
    });
  }

  retire(session: string) {
    this.streams.delete(session);
  }

  receive(
    event: SessionDelivery,
    apply: Delivery,
    ack: SendPosition,
    resync: SendPosition,
    report: (error: unknown) => void,
  ) {
    const session = event.session_id;
    const stream = this.current(session);
    if (!stream || stream.id !== event.stream_id || stream.epoch !== event.epoch) return;
    const current = () => this.current(session) === stream;
    stream.chain = stream.chain
      .then(async () => {
        if (!current()) return;
        const through = BigInt(event.kind === 'session_batch' ? event.last_seq : event.through_seq);
        if (through > stream.applied) {
          if (event.kind === 'session_batch' && BigInt(event.first_seq) !== stream.applied + 1n) {
            if (!stream.recovering) {
              stream.recovering = true;
              void resync(position(stream))
                .catch(report)
                .finally(() => (stream.recovering = false));
            }
            return;
          }
          await apply(event);
          if (!current()) return;
          stream.applied = through;
        }
        if (!stream.acking) {
          stream.acking = true;
          void (async () => {
            try {
              let sent: bigint;
              do {
                sent = stream.applied;
                await ack(position(stream));
              } while (current() && stream.applied > sent);
            } finally {
              stream.acking = false;
            }
          })().catch(report);
        }
      })
      .catch(report);
    return stream.chain;
  }
}

function position(stream: Stream): Position {
  return { streamId: stream.id, epoch: stream.epoch, appliedThrough: stream.applied.toString() };
}
