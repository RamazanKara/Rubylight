// A visit needs both the non-exportable key in IndexedDB and a separate random
// handle. Neither a copied database nor the host's reply alone can sign in.
import type { WorkAuthGrant } from './work';
import { hexBytesOf } from './browser-key';
import { SignallingError, type Message } from './signalling';

const STORE = 'visits';
export const VISIT = 'rubylight.work.visit';
type Saved = Omit<WorkAuthGrant, 'grantToken'>;
type Handle = { id: string; token: string; tab: string };

function handle(): Handle | null {
  try {
    const value = JSON.parse(localStorage.getItem(VISIT) ?? 'null');
    return value && typeof value.id === 'string' && typeof value.token === 'string' && typeof value.tab === 'string' ? value : null;
  } catch {
    return null;
  }
}

function database<T>(operate: (store: IDBObjectStore) => IDBRequest<T> | undefined): Promise<T | undefined> {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open('rubylight.work', 1);
    open.onupgradeneeded = () => open.result.createObjectStore(STORE);
    open.onerror = () => reject(open.error);
    open.onblocked = () => reject(new Error());
    open.onsuccess = () => {
      const db = open.result;
      try {
        const tx = db.transaction(STORE, 'readwrite');
        const result = operate(tx.objectStore(STORE));
        tx.oncomplete = () => resolve(result?.result);
        tx.onabort = () => reject(tx.error);
      } catch (error) {
        reject(error);
      } finally {
        db.close();
      }
    };
  });
}

// Each document claims the visit once. A suspended tab checks the claim again
// before retrying, even if its storage event hasn't run yet.
export class WorkVisit {
  private claim: Handle | null = null;

  current(): boolean {
    return !this.claim || handle()?.tab === this.claim.tab;
  }

  async save(grant: WorkAuthGrant) {
    const { grantToken, ...saved } = grant;
    const claim = { id: crypto.randomUUID(), token: grantToken, tab: crypto.randomUUID() };
    try {
      await database(store => {
        // Publish the handle under the same store lock as orphan cleanup.
        localStorage.setItem(VISIT, JSON.stringify(claim));
        store.clear();
        return store.put(saved, claim.id);
      });
      this.claim = claim;
    } catch {
      // Storage disabled. This page still has its key, but cannot leave a
      // reusable credential behind or fall back to a bearer token.
      if (handle()?.id === claim.id) {
        try { localStorage.removeItem(VISIT); } catch { /* storage unavailable */ }
      }
      await database(store => store.delete(claim.id)).catch(() => {});
    }
  }

  async clearOrphans() {
    // Another tab may have saved a new visit while IndexedDB was opening.
    await database(store => handle() ? undefined : store.clear()).catch(() => {});
  }

  async restore(): Promise<WorkAuthGrant | null> {
    const saved = handle();
    if (!saved) {
      await this.clearOrphans();
      return null;
    }
    if (this.claim && saved.id !== this.claim.id) return null;
    this.claim = { ...saved, tab: crypto.randomUUID() };
    try {
      localStorage.setItem(VISIT, JSON.stringify(this.claim));
      const visit: Saved | undefined = await database(store => store.get(saved.id));
      if (!this.current()) return null;
      if (visit && visit.expiresAtMs > Date.now() && visit.privateKey instanceof CryptoKey
        && !visit.privateKey.extractable && visit.privateKey.type === 'private'
        && visit.privateKey.algorithm.name === 'ECDSA' && visit.privateKey.usages.includes('sign')) {
        return { ...visit, grantToken: saved.token };
      }
    } catch {
      // Private or cleared storage starts at the code page.
    }
    await this.forget();
    return null;
  }

  async forget() {
    const claim = this.claim;
    if (claim && this.current()) {
      try { localStorage.removeItem(VISIT); } catch { /* already inaccessible */ }
      await database(store => store.delete(claim.id)).catch(() => {});
    }
    this.claim = null;
  }
}

export async function signVisit(grant: WorkAuthGrant, challenge: Message): Promise<string> {
  if (!grant.privateKey || grant.privateKey.extractable || !grant.certificate
    || challenge.certificate !== grant.certificate || typeof challenge.nonce !== 'string'
    || !/^[0-9a-f]{64}$/.test(challenge.nonce)) {
    throw new SignallingError('', 'revoked');
  }
  const bytes = new TextEncoder().encode([
    'rubylight/work/v1', challenge.nonce, grant.certificate, location.origin, grant.grantToken, grant.role, grant.generation,
  ].join('\n'));
  return hexBytesOf(await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, grant.privateKey, bytes));
}
