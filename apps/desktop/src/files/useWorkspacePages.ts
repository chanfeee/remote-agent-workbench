import { useEffect, useRef, useState } from 'react';
import { failure } from '../bridge/client';

type Cursor = string | number;
interface Page<Item, Key extends Cursor> {
  items: Item[];
  next: Key | null;
  truncated: boolean;
}
type Load<Item, Key extends Cursor> = (cursor?: Key) => Promise<Page<Item, Key>>;
export function useWorkspacePages<Item, Key extends Cursor>(load: Load<Item, Key>, delay = 0) {
  const [state, setState] = useState<{
    load: Load<Item, Key>;
    page: Page<Item, Key>;
    loading: boolean;
    error: string;
  }>();
  const generation = useRef(0);
  const pending = useRef(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const request = ++generation.current;
    pending.current = true;
    const timer = window.setTimeout(() => {
      void load()
        .then(
          (page) => {
            if (request === generation.current) setState({ load, page, loading: false, error: '' });
          },
          (error) => {
            if (request === generation.current)
              setState({
                load,
                page: { items: [], next: null, truncated: false },
                loading: false,
                error: failure(error).message,
              });
          },
        )
        .finally(() => {
          if (request === generation.current) pending.current = false;
        });
    }, delay);
    return () => {
      ++generation.current;
      window.clearTimeout(timer);
    };
  }, [load, delay, attempt]);
  const current = state?.load === load ? state : undefined;
  const more = async () => {
    if (!current || current.page.next === null || pending.current) return;
    const request = generation.current;
    pending.current = true;
    setState({ ...current, loading: true, error: '' });
    try {
      const page = await load(current.page.next);
      if (request === generation.current)
        setState({ load, page: { ...page, items: [...current.page.items, ...page.items] }, loading: false, error: '' });
    } catch (error) {
      if (request === generation.current) setState({ ...current, loading: false, error: failure(error).message });
    } finally {
      if (request === generation.current) pending.current = false;
    }
  };
  return {
    items: current?.page.items ?? [],
    next: current?.page.next ?? null,
    truncated: current?.page.truncated ?? false,
    loading: current?.loading ?? true,
    error: current?.error ?? '',
    more: () => void more(),
    retry: () => {
      setState(undefined);
      setAttempt((value) => value + 1);
    },
  };
}
