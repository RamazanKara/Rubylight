<script lang="ts">
  /** The desktop's own screen: its size, how large things are on it and which way up it is. */
  import Field from '../components/Field.svelte';
  import FailureText from '../components/FailureText.svelte';
  import WorkButton from './WorkButton.svelte';
  import WorkPanel, { revealFailure } from './WorkPanel.svelte';
  import WorkSegments from './WorkSegments.svelte';
  import { percent } from '../lib/i18n';
  import {
    WORK_DISPLAY_MAX_DIM,
    WORK_DISPLAY_MAX_SCALE,
    WORK_DISPLAY_MIN_DIM,
    WORK_DISPLAY_MIN_SCALE,
    validateWorkDisplayConfig,
    type WorkDisplayConfig,
    type WorkDisplayOrientation,
    type WorkDisplayTarget,
  } from '../lib/webrtc/work';

  let {
    display,
    applying = false,
    errorMessage = '',
    ondismiss,
    onapply,
    onclose,
  }: {
    display: WorkDisplayTarget;
    applying?: boolean;
    errorMessage?: string;
    ondismiss: () => void;
    onapply: (config: WorkDisplayConfig) => Promise<void> | void;
    onclose: () => void;
  } = $props();

  const uid = $props.id();
  const formId = `${uid}-form`;
  let width = $state(1920);
  let height = $state(1080);
  let scalePercent = $state(100);
  let orientation = $state<WorkDisplayOrientation>(0);
  let syncedSnapshot = $state('');

  $effect(() => {
    const snap = `${display.id}:${display.width}x${display.height}@${display.scalePercent ?? 100}:${display.orientation ?? 0}`;
    if (snap !== syncedSnapshot) {
      syncedSnapshot = snap;
      width = display.width;
      height = display.height;
      scalePercent = display.scalePercent ?? 100;
      orientation = display.orientation ?? 0;
    }
  });

  const isPortrait = $derived(orientation === 90 || orientation === 270);

  const PRESETS = $derived(
    [
      { value: 1080, label: '1080p', long: 1920 },
      { value: 1440, label: '1440p', long: 2560 },
      { value: 2160, label: '4K', long: 3840 },
    ].map((preset) => ({ ...preset, width: isPortrait ? preset.value : preset.long, height: isPortrait ? preset.long : preset.value })),
  );
  const preset = $derived(PRESETS.find((p) => p.width === width && p.height === height)?.value ?? null);

  const SCALES = [100, 125, 150, 200].map((value) => ({ value, label: percent(value) }));

  const ORIENTATIONS: readonly { value: WorkDisplayOrientation; label: string }[] = [
    { value: 0, label: 'Landscape' },
    { value: 90, label: 'Portrait' },
    { value: 180, label: 'Landscape, upside down' },
    { value: 270, label: 'Portrait, upside down' },
  ];

  const validation = $derived(
    validateWorkDisplayConfig({
      displayId: display.id,
      width,
      height,
      scalePercent,
      orientation,
    }),
  );

  const changed = $derived(
    width !== display.width ||
      height !== display.height ||
      scalePercent !== (display.scalePercent ?? 100) ||
      orientation !== (display.orientation ?? 0),
  );

  function handleOrientationChange(next: WorkDisplayOrientation) {
    const prevPortrait = orientation === 90 || orientation === 270;
    const nextPortrait = next === 90 || next === 270;
    orientation = next;
    if (prevPortrait !== nextPortrait) {
      const nextWidth = height;
      const nextHeight = width;
      width = nextWidth;
      height = nextHeight;
    }
  }

  function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    if (!validation.valid || applying) return;
    void onapply({
      displayId: display.id,
      width,
      height,
      scalePercent,
      orientation,
    });
  }
</script>

{#snippet foot()}
  <WorkButton variant="ghost" disabled={applying} onclick={onclose}>Cancel</WorkButton>
  <WorkButton variant="primary" type="submit" form={formId} disabled={!validation.valid} busy={applying}>
    {applying ? 'Applying…' : 'Apply'}
  </WorkButton>
{/snippet}

<WorkPanel title="Display" closeLabel="Close display" {onclose} foot={changed || applying ? foot : undefined}>
  {#if errorMessage}
    <div class="notice danger" role="alert" {@attach revealFailure}>
      <FailureText title="The second desktop couldn’t change the display." detail={errorMessage} />
      <WorkButton variant="ghost" icon="x" label="Dismiss" onclick={ondismiss} />
    </div>
  {/if}

  <form id={formId} onsubmit={handleSubmit}>
    <section>
      <WorkSegments
        legend="Size"
        options={PRESETS}
        value={preset}
        disabled={applying}
        onchange={(next) => {
          const chosen = PRESETS.find((p) => p.value === next);
          if (chosen) ({ width, height } = chosen);
        }}
      />
      <div class="pair">
        <Field label="Width" id="{uid}-w" error={validation.widthError}>
          <input
            id="{uid}-w"
            class="input num"
            type="number"
            min={WORK_DISPLAY_MIN_DIM}
            max={WORK_DISPLAY_MAX_DIM}
            step="2"
            disabled={applying}
            aria-invalid={Boolean(validation.widthError)}
            aria-describedby={validation.widthError ? `${uid}-w-error` : undefined}
            bind:value={width}
          />
        </Field>
        <Field label="Height" id="{uid}-h" error={validation.heightError}>
          <input
            id="{uid}-h"
            class="input num"
            type="number"
            min={WORK_DISPLAY_MIN_DIM}
            max={WORK_DISPLAY_MAX_DIM}
            step="1"
            disabled={applying}
            aria-invalid={Boolean(validation.heightError)}
            aria-describedby={validation.heightError ? `${uid}-h-error` : undefined}
            bind:value={height}
          />
        </Field>
      </div>
    </section>

    <section>
      <WorkSegments
        legend="Scale"
        options={SCALES}
        value={scalePercent}
        disabled={applying}
        onchange={(next) => (scalePercent = next)}
      />
      <Field label="Exact scale in percent" id="{uid}-scale" error={validation.scaleError}>
        <input
          id="{uid}-scale"
          class="input num"
          type="number"
          min={WORK_DISPLAY_MIN_SCALE}
          max={WORK_DISPLAY_MAX_SCALE}
          step="1"
          disabled={applying}
          aria-invalid={Boolean(validation.scaleError)}
          aria-describedby={validation.scaleError ? `${uid}-scale-error` : undefined}
          bind:value={scalePercent}
        />
      </Field>
    </section>

    <Field label="Which way up" id="{uid}-turn" error={validation.orientationError}>
      <select
        id="{uid}-turn"
        class="select"
        disabled={applying}
        value={orientation}
        onchange={(e) => handleOrientationChange(Number(e.currentTarget.value) as WorkDisplayOrientation)}
      >
        {#each ORIENTATIONS as item (item.value)}<option value={item.value}>{item.label}</option>{/each}
      </select>
    </Field>
  </form>
</WorkPanel>

<style>
  form {
    display: grid;
    gap: var(--space-5);
  }
  .pair {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--space-3);
  }
</style>
