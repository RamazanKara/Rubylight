<script lang="ts">
  // Global banner for waiting guest join requests on pages outside Home (issue #246):
  // when a game is started from Library, the player still sees and answers join requests
  // without switching back to Home.
  import { api, type GuestPermission, type JoinWaiting, type SessionGuestsStatus } from '../lib/api';
  import { failed, notify } from '../lib/feedback.svelte';
  import { PERMISSIONS, STAYS, staySeconds } from '../lib/session-guests';
  import { refreshGuests, session } from '../lib/session.svelte';
  import Button from './Button.svelte';
  import Icon from './Icon.svelte';
  import Select from './Select.svelte';

  let { status }: { status: SessionGuestsStatus } = $props();

  const first = $derived(status.waiting[0]);
  let running = $state<string | null>(null);
  let chosen = $state<Record<number, GuestPermission>>({});
  let stays = $state<Record<number, string>>({});

  async function run(action: string, task: () => Promise<SessionGuestsStatus>, done: string, failure: string) {
    running = action;
    try {
      const next = await task();
      session.guestStatus = next;
      notify(done, 'ok');
    } catch (error) {
      failed(failure, error);
      await refreshGuests().catch(() => {});
    } finally {
      running = null;
    }
  }

  const approve = ({ id, name, permission }: JoinWaiting) =>
    run(
      `approve:${id}`,
      () => api.sessionGuests.approve(id, chosen[id] ?? permission, staySeconds(stays[id] ?? 'game')),
      `${name} joined`,
      `Couldn’t let ${name} in`,
    );
  const deny = (id: number, name: string) =>
    run(`deny:${id}`, () => api.sessionGuests.deny(id), `${name} was not let in`, `Couldn’t turn ${name} down`);
</script>

{#if first}
  <div class="banner" role="region" aria-label="Guest join request">
    <Icon name="gamepad" />
    <div class="text">
      <strong class="name">{first.name} wants to join the running game.</strong>
      <span class="muted">
        <span class="num">{first.seconds_left} s left</span>{status.waiting.length > 1
          ? ` · ${status.waiting.length - 1} more waiting.`
          : '.'}
      </span>
    </div>
    <span class="controls">
      <Select
        aria-label="What {first.name} may do"
        value={chosen[first.id] ?? first.permission}
        options={[...PERMISSIONS]}
        onchange={(value) => (chosen[first.id] = value as GuestPermission)}
      />
      <Select
        aria-label="How long {first.name} may stay"
        value={stays[first.id] ?? 'game'}
        options={STAYS.map(({ value, label }) => ({ value, label }))}
        onchange={(value) => (stays[first.id] = value)}
      />
      <Button
        variant="primary"
        size="sm"
        busy={running === `approve:${first.id}`}
        disabled={running !== null}
        onclick={() => approve(first)}>Let in</Button
      >
      <Button
        variant="ghost"
        size="sm"
        busy={running === `deny:${first.id}`}
        disabled={running !== null}
        onclick={() => deny(first.id, first.name)}>Deny</Button
      >
    </span>
  </div>
{/if}

<style>
  .banner {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-radius: var(--radius-lg);
    background: var(--panel);
    box-shadow: var(--edge), var(--shadow-raised);
    flex-wrap: wrap;
  }
  /* Someone is waiting: the mark is ruby, the words and the surface stay calm. */
  .banner > :global(svg) {
    flex: none;
    color: var(--accent-text);
  }
  .text {
    display: grid;
    flex: 1;
    min-width: 200px;
    font-size: var(--text-sm);
  }
  .name {
    overflow-wrap: anywhere;
  }
  .controls {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
</style>
