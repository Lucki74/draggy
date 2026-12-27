type Request = { result?: unknown; onsuccess?: () => void; onupgradeneeded?: () => void };

/** Just enough of IndexedDB for one store: jsdom has none. `stored` is what a restart would find. */
export function fakeIndexedDb(stored: Map<string, unknown>) {
  const answer = (result?: unknown): Request => {
    const request: Request = { result };
    setTimeout(() => request.onsuccess?.());
    return request;
  };
  const store = {
    get: (key: string) => answer(stored.get(key)),
    getAllKeys: () => answer([...stored.keys()]),
    put: (value: unknown, key: string) => answer(void stored.set(key, structuredClone(value))),
    delete: (key: string) => answer(void stored.delete(key)),
  };
  const database = { createObjectStore: () => store, transaction: () => ({ objectStore: () => store }) };
  return {
    open: () => {
      const request = answer(database);
      setTimeout(() => request.onupgradeneeded?.());
      return request;
    },
  } as unknown as IDBFactory;
}
