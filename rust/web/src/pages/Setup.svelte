<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import Disclosure from '../components/Disclosure.svelte';
  import FailureText from '../components/FailureText.svelte';
  import AuthLayout from '../components/AuthLayout.svelte';
  import Button from '../components/Button.svelte';
  import CopyButton from '../components/CopyButton.svelte';
  import Field from '../components/Field.svelte';
  import PasswordField from '../components/shell/PasswordField.svelte';
  import PendingRequest from '../components/devices/PendingRequest.svelte';
  import { APP_PAGE } from '../components/devices/app-qr';
  import { hasPairingAddress } from '../components/devices/pairLink';
  import { QrRequest } from '../components/devices/qr-request.svelte';
  import { api } from '../lib/api';
  import { poll } from '../lib/format';
  import { navigate } from '../lib/router.svelte';
  import { checkSession, pendingKey, refreshMetadata, refreshPending, session } from '../lib/session.svelte';
  import { formatCountdown, shouldOfferPairStep } from './setup-flow';

  let username = $state('admin');
  let showUsername = $state(false);
  let password = $state('');
  let busy = $state(false);
  // Preserve first-run sign-in behaviour while letting a shared browser opt out.
  let remember = $state(true);
  let created = $state(false);
  let step = $state<'account' | 'pair'>('account');
  let method = $state<'qr' | 'pin'>('qr');
  let checking = $state(false);
  let error = $state('');
  /** Create account was pressed: missing or short values show their message from then on. */
  let tried = $state(false);

  const qr = new QrRequest();
  let now = $state(Date.now());
  const { codes, busy: qrBusy, error: qrError, code } = $derived(qr);
  const left = $derived(code ? Math.max(0, Math.ceil((qr.expires - now) / 1000)) : 0);
  const expired = $derived(qr.expired(now));
  const countdown = $derived(formatCountdown(left));
  const qrImage = $derived(code ? `data:image/svg+xml;charset=utf-8,${encodeURIComponent(code.svg)}` : '');
  const canQr = $derived(hasPairingAddress(session.metadata) && session.metadata?.qr_pairing !== false);
  const asking = $derived(session.pending.length > 0);
  const showingPin = $derived(!canQr || asking || method === 'pin');

  // The button stays a ready primary button; what is missing shows on the field when it is pressed.
  /** The host takes the first account from this PC only; an address other than localhost may be a phone's. */
  const local = typeof location === 'undefined' || ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname);
  const problems = $derived({
    username: username.trim() ? '' : 'Enter a username.',
    password: [...password].length >= 8 ? '' : 'Use at least 8 characters.',
  });
  const usernameError = $derived(tried ? problems.username : '');
  const passwordError = $derived(tried ? problems.password : '');

  onDestroy(() => qr.dispose());

  $effect(() => {
    if (step !== 'pair' || !code || expired) return;
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  // Mint the one-time QR code only after sign-in, while Step 2 is showing QR.
  $effect(() => {
    if (step !== 'pair' || session.state !== 'signed-in' || showingPin) return;
    untrack(() => {
      if (!code && !qrBusy && !qrError) void createQr();
    });
  });

  // Watch for the first paired device (QR or PIN) and go straight to Home as soon as it pairs.
  $effect(() => {
    if (step !== 'pair' || session.state !== 'signed-in') return;
    let active = true;
    const stopPending = poll(() => refreshPending().catch(() => {}), 2000);
    const stopClients = poll(async () => {
      try {
        const list = (await api.clients.list()).clients;
        if (!active || !list.length) return;
        refreshMetadata().catch(() => {});
        navigate('/', { replace: true });
      } catch {
        // Keep waiting; the next poll retries.
      }
    }, 2000);
    return () => {
      active = false;
      stopPending();
      stopClients();
    };
  });

  async function createQr() {
    await qr.create();
    now = Date.now();
  }

  async function checkPin() {
    if (checking) return;
    checking = true;
    try {
      await refreshPending();
      const list = (await api.clients.list()).clients;
      if (list.length) {
        refreshMetadata().catch(() => {});
        navigate('/', { replace: true });
      }
    } catch {
      // Keep the waiting state calm if a check fails.
    } finally {
      checking = false;
    }
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy || created) return;
    // Saved values can arrive without input events from a password manager.
    const form = new FormData(event.currentTarget as HTMLFormElement);
    username = String(form.get('username') ?? '');
    password = String(form.get('password') ?? '');
    error = '';
    tried = true;
    const first = problems.username ? 'new-username' : problems.password ? 'new-password' : '';
    if (first) {
      if (problems.username) {
        showUsername = true;
        await tick();
      }
      document.getElementById(first)?.focus();
      return;
    }
    busy = true;
    const trimmed = username.trim();
    const persist = remember;
    let accountSaved = false;
    try {
      // The API also serves password changes, which have a separate confirmation field.
      await api.auth.setPassword({ newUsername: trimmed, newPassword: password, confirmNewPassword: password });
      accountSaved = true;
      await api.auth.login(trimmed, password, persist);
      await checkSession({ stayOnSetup: true });
      const meta = await refreshMetadata().catch(() => null);
      if (shouldOfferPairStep(meta)) {
        step = 'pair';
      } else {
        navigate('/', { replace: true });
      }
    } catch (failure) {
      // Creating the account and starting the browser session are separate
      // requests. Never repeat a successful password change to retry sign-in.
      if (accountSaved) {
        created = true;
        password = '';
      }
      error = failure instanceof Error ? failure.message : String(failure);
    } finally {
      busy = false;
    }
  }

  function signIn() {
    navigate('/login', { replace: true });
    void checkSession();
  }

  function skipToHome() {
    navigate('/', { replace: true });
  }
</script>

<AuthLayout art>
  {#if created}
    <header>
      <h1>Account created</h1>
    </header>
    <div class="notice danger" role="alert"><FailureText title="This PC could not sign you in." detail={error} /></div>
    <Button variant="primary" onclick={signIn}>Continue to sign in</Button>
  {:else if step === 'pair'}
    <ol class="steps" aria-label="Setup steps">
      <li class="step done"><span class="dot" aria-hidden="true">✓</span><span>Password</span></li>
      <li class="step active" aria-current="step"><span class="dot" aria-hidden="true">2</span><span>Pair device</span></li>
    </ol>
    <header>
      <h1>Pair your first device</h1>
      <p>Scan with Nightjar on your phone, tablet, TV or laptop on the same network.</p>
    </header>
    {#if showingPin}
      <div class="pair-box pin-box">
        {#if asking}
          <ul class="requests" aria-label="Waiting for a PIN">
            {#each session.pending as request (pendingKey(request))}
              <PendingRequest {request} access="play" />
            {/each}
          </ul>
        {:else}
          <p class="pin-hint">Enter the four-digit PIN shown on your device when its request appears here.</p>
          {#if session.metadata?.pc_address}
            <div class="pc-address">
              <span class="num">{session.metadata.pc_address}</span>
              <CopyButton value={session.metadata.pc_address} label="Copy address" what="the address" />
            </div>
          {/if}
        {/if}
        <div class="pair-actions">
          <Button size="sm" icon="refresh" busy={checking} onclick={checkPin}>Check again</Button>
          {#if canQr && !asking}
            <Button size="sm" onclick={() => (method = 'qr')}>Show QR code</Button>
          {/if}
        </div>
      </div>
    {:else}
      <div class="pair-box qr-box">
        <div class="qr-frame" class:expired aria-busy={qrBusy && !code}>
          {#if code}
            <img src={qrImage} alt="Pairing QR code for {code.address}" width="160" height="160" />
          {:else}
            <span class="qr-blank" aria-hidden="true"></span>
          {/if}
          {#if expired}
            <div class="qr-again"><Button variant="primary" size="sm" busy={qrBusy} onclick={createQr}>Show a new code</Button></div>
          {/if}
        </div>
        <div class="qr-meta" aria-live="polite">
          {#if qrError}
            <div class="notice danger" role="alert"><FailureText title="The QR code could not be made." detail={qrError} /></div>
            <Button size="sm" busy={qrBusy} onclick={createQr}>Try again</Button>
          {:else if !code}
            <p class="muted">Making a code…</p>
          {:else if expired}
            <p><strong>This code expired.</strong> Codes last three minutes and work once.</p>
          {:else}
            <p class="qr-expiry" aria-live="off">Works once, for <span class="num">{countdown}</span>.</p>
            <div class="pair-actions">
              <CopyButton value={code.uri} label="Copy link" what="the pairing link" showLabel />
              <Button size="sm" onclick={() => (method = 'pin')}>Use PIN</Button>
            </div>
          {/if}
          {#if codes.length > 1}
            <select class="select" aria-label="Address your device reaches" bind:value={qr.chosen}>
              {#each codes as option (option.address)}<option value={option.address}>{option.address}</option>{/each}
            </select>
          {/if}
          <p class="get-app">Get Nightjar at <a href="https://{APP_PAGE}" target="_blank" rel="noreferrer">{APP_PAGE}</a></p>
        </div>
      </div>
    {/if}
    <div class="pair-foot">
      <span class="muted">Waiting for your device…</span>
      <Button variant="ghost" size="sm" onclick={skipToHome}>Skip for now</Button>
    </div>
  {:else}
    <ol class="steps" aria-label="Setup steps">
      <li class="step active" aria-current="step"><span class="dot" aria-hidden="true">1</span><span>Password</span></li>
      <li class="step"><span class="dot" aria-hidden="true">2</span><span>Pair device</span></li>
    </ol>
    <header>
      <h1>Set up Rubylight</h1>
      <p>Choose a password for this PC. You can change the username too.</p>
      {#if !local}<p class="elsewhere">On another device? Open this page on the PC itself: only there can the first account be made.</p>{/if}
    </header>
    <form onsubmit={submit} novalidate>
      <Disclosure title="Username" meta={username.trim()} variant="inline" bind:open={showUsername}>
        <Field label="Username" id="new-username" error={usernameError || undefined}>
          <input id="new-username" name="username" class="input" autocomplete="username" autocapitalize="none" spellcheck="false" required readonly={busy}
            aria-invalid={usernameError ? true : undefined} aria-describedby={usernameError ? 'new-username-error' : undefined} bind:value={username} />
        </Field>
      </Disclosure>
      <PasswordField id="new-password" name="password" label="Password" hint="At least 8 characters." error={passwordError} creating {busy} bind:value={password} />
      <label class="remember" inert={busy}><input type="checkbox" bind:checked={remember} /> Keep me signed in on this browser</label>
      {#if error}<div class="notice danger" role="alert"><FailureText title="This PC could not create the account." detail={error} /></div>{/if}
      <Button type="submit" variant="primary" {busy}>Create account</Button>
    </form>
  {/if}
</AuthLayout>

<style>
  .steps {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-xs);
    color: var(--muted);
  }
  .step {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1-5);
  }
  .step.active {
    color: var(--ink);
    font-weight: var(--weight-semibold);
  }
  .step.done {
    color: var(--ok);
  }
  .dot {
    display: grid;
    place-items: center;
    width: var(--space-5);
    height: var(--space-5);
    border-radius: var(--radius-pill);
    background: var(--control);
    color: var(--ink-2);
    font-size: var(--text-xs);
    font-weight: var(--weight-semibold);
  }
  .step.active .dot {
    background: var(--accent);
    color: var(--accent-ink);
  }
  .step.done .dot {
    background: var(--ok-soft);
    color: var(--ok);
  }
  .elsewhere {
    margin-top: var(--space-2);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .input[aria-invalid='true'] {
    border-color: var(--danger);
  }
  .pair-box {
    display: grid;
    gap: var(--space-4);
    padding: var(--space-4);
    border-radius: var(--radius-lg);
    background: var(--sunken);
  }
  .qr-box {
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
  }
  .qr-frame {
    position: relative;
    width: 128px;
    height: 128px;
    padding: var(--space-2);
    border-radius: var(--radius);
    background: var(--qr-paper);
    box-shadow: var(--edge), var(--shadow);
  }
  .qr-frame img,
  .qr-blank {
    display: block;
    width: 100%;
    height: 100%;
  }
  .qr-frame.expired img {
    opacity: 0.16;
  }
  .qr-again {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    padding: var(--space-2);
  }
  .qr-meta {
    display: grid;
    gap: var(--space-2);
    min-width: 0;
  }
  .qr-expiry {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-semibold);
    color: var(--ink);
  }
  .pair-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
  }
  .get-app {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .pin-hint {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--ink-2);
  }
  .pc-address {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius);
    background: var(--panel);
  }
  .requests {
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-3);
  }
  .pair-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding-top: var(--space-3);
    border-top: 1px solid var(--line);
    font-size: var(--text-xs);
  }
  @media (max-width: 440px) {
    .qr-box {
      grid-template-columns: minmax(0, 1fr);
      justify-items: start;
    }
  }
</style>
