import { api, type AccessDuration, type PairingAccess, type PairingCode } from '../../lib/api';

/** Serialize code creation on the host, coalescing changes to the latest access choice. */
export class QrRequest {
  codes = $state<PairingCode[]>([]);
  chosen = $state('');
  expires = $state(0);
  busy = $state(false);
  error = $state('');
  private access?: PairingAccess;
  private period?: AccessDuration;
  private generation = 0;
  private disposed = false;

  get code() {
    return this.codes.find(code => code.address === this.chosen) ?? this.codes[0];
  }

  expired(now: number) {
    return Boolean(this.code) && this.expires <= now;
  }

  dispose() {
    this.disposed = true;
  }

  async create(access?: PairingAccess, period?: AccessDuration) {
    if (this.disposed) return;
    this.access = access;
    this.period = period;
    this.generation++;
    this.codes = [];
    this.error = '';
    if (this.busy) return;
    this.busy = true;
    while (!this.disposed) {
      const generation = this.generation;
      try {
        // The answer holds every address. Naming the chosen one would only be refused once the PC lost it.
        const result = await api.clients.pairingQr('', this.access, this.period);
        if (this.disposed || generation !== this.generation) continue;
        this.codes = result.codes;
        this.chosen = this.code?.address ?? '';
        this.expires = Date.now() + result.expires_in_seconds * 1000;
      } catch (failure) {
        if (this.disposed || generation !== this.generation) continue;
        this.error = failure instanceof Error ? failure.message : String(failure);
      }
      break;
    }
    this.busy = false;
  }
}
