<script lang="ts">
  import { onDestroy } from 'svelte';
  import Banner from '../Banner.svelte';
  import Button from '../Button.svelte';
  import Toggle from '../Toggle.svelte';
  import { api, type BackupInspection } from '../../lib/api';
  import { confirm, failed, notify } from '../../lib/feedback.svelte';
  import { session } from '../../lib/session.svelte';
  import { backupFileName, changeLabel, fileProblem, restoreNote } from './backup';
  import { backAfterRestart } from './host';
  import Topic from './Topic.svelte';
  import { reason } from './util';

  let secrets = $state(false);
  let exporting = $state(false);
  let checking = $state(false);
  let restoring = $state(false);
  let late = $state(false);
  let problem = $state('');
  let inspection = $state<BackupInspection | null>(null);
  let fileInput = $state<HTMLInputElement>();
  let alive = true;
  onDestroy(() => (alive = false));

  async function download() {
    const includeSecrets = secrets;
    if (includeSecrets) {
      const ok = await confirm({
        title: 'Include secrets?',
        message:
          'The file will hold this PC’s pairing identity, the paired devices’ certificates, the console sign-in, API tokens and webhook secrets. Anyone with the file can pose as this PC to your devices. Keep it somewhere private.',
        confirm: 'Download with secrets',
        danger: true,
      });
      if (!ok) return;
    }
    exporting = true;
    try {
      const blob = await api.backup.export(includeSecrets);
      const url = URL.createObjectURL(blob);
      const link = document.createElement('a');
      link.href = url;
      link.download = backupFileName(includeSecrets);
      document.body.append(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (error) {
      failed('The backup failed', error, 'danger');
    } finally {
      exporting = false;
    }
  }

  async function check(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    inspection = null;
    problem = fileProblem(file);
    if (problem) return;
    checking = true;
    try {
      inspection = await api.backup.inspect(file);
    } catch (error) {
      problem = reason(error);
    } finally {
      checking = false;
    }
  }

  async function restore() {
    if (!inspection) return;
    const ok = await confirm({
      title: 'Restore these settings?',
      message: restoreNote(inspection),
      confirm: 'Restore and restart',
      danger: inspection.summary.secrets,
    });
    if (!ok) return;
    restoring = true;
    let saved: string | undefined;
    try {
      saved = (await api.backup.restore(inspection.token)).saved;
    } catch (error) {
      restoring = false;
      failed('The restore failed', error, 'danger');
      return;
    }
    const back = await backAfterRestart(() => alive);
    if (!alive) return;
    restoring = false;
    inspection = null;
    if (back) {
      const restoreWarning = session.metadata?.warnings.find((w) => w.code === 'settings_restore');
      if (restoreWarning) {
        problem = restoreWarning.message;
        failed('Settings restore failed', restoreWarning.message, 'danger');
      } else {
        // The pre-restore snapshot is the rollback handle if the restored settings misbehave.
        notify(`Settings restored. Your previous settings were saved as ${saved ?? 'a backup'}.`, 'info');
      }
    } else {
      late = true;
    }
  }
</script>

<!-- Troubleshoot's settings backup (/troubleshoot#backup); the tray's Restore settings opens it. -->
<Topic
  id="backup"
  title="Settings backup"
  text="One file with the settings, apps, covers, each device’s own settings, game settings files and webhooks. Restore it here on this PC or another one."
>
  {#snippet actions()}
    <Button icon="download" busy={exporting} disabled={restoring} onclick={download}>Download backup</Button>
    <Button icon="upload" busy={checking} disabled={restoring || exporting} onclick={() => fileInput?.click()}>Restore from file</Button>
  {/snippet}
  <Toggle
    bind:checked={secrets}
    disabled={exporting}
    label="Include pairing identity and sign-in"
    hint="Secrets: this PC’s pairing certificate and key, paired devices, console sign-in, API tokens and webhook secrets. Without them, a restore keeps this PC’s own."
  />
  {#if secrets}
    <Banner tone="warn">Anyone with this file can pose as this PC to your paired devices and sign in to this console. Keep it private.</Banner>
  {/if}
  <input
    bind:this={fileInput}
    class="visually-hidden"
    type="file"
    accept=".zip,application/zip"
    tabindex="-1"
    aria-label="Restore from file"
    onchange={check}
  />
  {#if problem}
    <Banner tone="danger" title="This file can’t be restored" live>{problem}</Banner>
  {/if}
  {#if late}
    <Banner tone="warn" live>Rubylight has not come back after 90 seconds. Check the PC, then reload this page.</Banner>
  {/if}
  {#if inspection}
    <div class="review" aria-live="polite">
      <p>{restoreNote(inspection)}</p>
      <dl class="facts">
        {#each inspection.summary.changes as change (change.item)}
          <dt>{changeLabel(change.item)}</dt>
          <dd>{change.detail}</dd>
        {/each}
      </dl>
      <div class="row">
        <Button variant={inspection.summary.secrets ? 'danger' : 'primary'} busy={restoring} onclick={restore}>Restore and restart</Button>
        <Button variant="ghost" disabled={restoring} onclick={() => (inspection = null)}>Cancel</Button>
      </div>
    </div>
  {/if}
</Topic>

<style>
  .review {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    border-radius: var(--radius);
    background: var(--sunken);
    font-size: var(--text-sm);
  }
</style>
