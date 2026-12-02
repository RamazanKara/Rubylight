<script lang="ts">
  import Field from '../Field.svelte';
  import Toggle from '../Toggle.svelte';
  import DisplayTopologyCanvas from './DisplayTopologyCanvas.svelte';
  import type { DisplayDevice } from '../../lib/api';
  import {
    DISPLAY_OVERRIDE_OPTIONS,
    learnedLayoutLabel,
    VIRTUAL_DISPLAY_LAYOUTS,
    VIRTUAL_DISPLAY_MODES,
    type DisplayOverride,
    type Draft,
  } from './device';

  let {
    uid,
    draft = $bindable(),
    displays,
    displaysError,
    hostLayout,
    modeInvalid,
  }: {
    uid: string;
    draft: Draft;
    displays: DisplayDevice[] | null;
    displaysError: string;
    hostLayout: string;
    modeInvalid: boolean;
  } = $props();

  const displayOptions = $derived.by(() => {
    const current = draft.output_name_override;
    const options: { value: string; label: string }[] = [];
    for (const display of displays ?? []) {
      // The host matches the override against the device id or the display name.
      const isCurrent =
        current !== '' &&
        [display.device_id, display.display_name].some((value) => value.toLowerCase() === current.toLowerCase());
      const value = isCurrent ? current : display.device_id || display.display_name;
      if (!value || options.some((option) => option.value === value)) continue;
      const name = display.friendly_name || `Display ${options.length + 1}`;
      options.push({ value, label: display.primary ? `${name}, primary` : name });
    }
    if (current && !options.some((option) => option.value === current)) {
      options.unshift({ value: current, label: displays ? 'Saved display (not connected)' : 'Saved display' });
    }
    return options;
  });

  const layoutHint = $derived(
    VIRTUAL_DISPLAY_LAYOUTS.find((layout) => layout.value === draft.virtual_display_layout)?.hint ??
      'How physical monitors behave while this device streams on a virtual display.',
  );

  /** The layout a stream learned for this device, as the editor names it, while the host's layout still lets it apply. */
  const learnedLayout = $derived(learnedLayoutLabel(draft, hostLayout));

  /** A stored display override none of its choices shows, as the preset select does. */
  function unknownDisplay(key: DisplayOverride): boolean {
    const value = draft.display[key];
    return value !== '' && !DISPLAY_OVERRIDE_OPTIONS[key].some((option) => option.value === value);
  }
</script>

<p class="note">“Use the host setting” follows the value in Settings.</p>
{#if displays?.length}
  <DisplayTopologyCanvas {displays} target={draft.output_name_override} targetLabel="This device streams here" />
{/if}
<div class="form-grid">
  <Field
    label="Display"
    id="{uid}-display"
    hint="Physical monitor to stream when this device does not use a virtual display."
    error={displaysError || undefined}
  >
    <select id="{uid}-display" class="select" bind:value={draft.output_name_override}>
      <option value="">Use the host setting</option>
      {#if displays === null}
        <option disabled value="-">Loading displays…</option>
      {/if}
      {#each displayOptions as option (option.value)}
        <option value={option.value}>{option.label}</option>
      {/each}
    </select>
  </Field>
  <Field
    label="Display mode"
    id="{uid}-display-mode"
    hint="Custom resolution and refresh rate (WIDTHxHEIGHTxREFRESH, such as 2560x1600x120). The stream keeps the device's requested size and frame rate; leave empty to match the device."
    error={modeInvalid ? 'Enter width × height × refresh rate, such as 1920x1080x59.94.' : undefined}
  >
    <input
      id="{uid}-display-mode"
      class="input mono"
      autocomplete="off"
      spellcheck="false"
      placeholder="Use the device’s display mode"
      bind:value={draft.display_mode}
    />
  </Field>
  <Field
    label="Virtual display"
    id="{uid}-mode"
    hint="Choose whether this device gets its own virtual display, shares one across devices, or streams a physical monitor."
  >
    <select id="{uid}-mode" class="select" bind:value={draft.virtual_display_mode}>
      <option value="">Use the host setting</option>
      {#each VIRTUAL_DISPLAY_MODES as mode (mode.value)}
        <option value={mode.value}>{mode.label}</option>
      {/each}
    </select>
  </Field>
  <Field label="Monitor layout while streaming" id="{uid}-layout" hint={layoutHint}>
    <select
      id="{uid}-layout"
      class="select"
      bind:value={draft.virtual_display_layout}
      onchange={() => (draft.virtual_display_layout_set_by_user = true)}
    >
      <option value="">Use the host setting</option>
      {#each VIRTUAL_DISPLAY_LAYOUTS as layout (layout.value)}
        <option value={layout.value}>{layout.label}</option>
      {/each}
    </select>
    {#if learnedLayout}
      <p class="learned">
        Learned from your last stream: {learnedLayout}.
        <button type="button" class="link" onclick={() => (draft.virtual_display_layout = '')}>Clear</button>
        it to follow the host setting again.
      </p>
    {/if}
  </Field>
  <Field
    label="Display rotation"
    id="{uid}-rotation"
    hint="Match device automatically rotates the display for portrait or landscape streams. Restores physical monitors after streaming (requires Windows Graphics Capture)."
    error={unknownDisplay('dd_rotation_option') ? `“${draft.display.dd_rotation_option}” is not a choice, so the host ignores it. Choose one.` : undefined}
  >
    <select id="{uid}-rotation" class="select" bind:value={draft.display.dd_rotation_option}>
      <option value="">Use the host setting</option>
      {#if unknownDisplay('dd_rotation_option')}
        <option value={draft.display.dd_rotation_option}>{draft.display.dd_rotation_option} (not a choice)</option>
      {/if}
      {#each DISPLAY_OVERRIDE_OPTIONS.dd_rotation_option as option (option.value)}
        <option value={option.value}>{option.label}</option>
      {/each}
    </select>
  </Field>
  {#if draft.display.dd_rotation_option === 'manual'}
    <Field
      label="Fixed rotation angle"
      id="{uid}-angle"
      hint="Clockwise rotation angle applied to the streamed display."
      error={unknownDisplay('dd_manual_rotation') ? `${draft.display.dd_manual_rotation} is not an angle the host takes. Choose one.` : undefined}
    >
      <select id="{uid}-angle" class="select" bind:value={draft.display.dd_manual_rotation}>
        <option value="">Use the host setting</option>
        {#if unknownDisplay('dd_manual_rotation')}
          <option value={draft.display.dd_manual_rotation}>{draft.display.dd_manual_rotation} (not an angle)</option>
        {/if}
        {#each DISPLAY_OVERRIDE_OPTIONS.dd_manual_rotation as option (option.value)}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
    </Field>
  {/if}
  <Field
    label="Virtual display scaling"
    id="{uid}-scale"
    hint="Windows text and app scaling for this device's display; an unsupported percentage prevents streams from starting. Scales physical monitors temporarily; a scale requested by Nightjar takes precedence on virtual displays."
    error={unknownDisplay('dd_virtual_display_scale') ? `${draft.display.dd_virtual_display_scale} is not a scale the host takes. Choose one.` : undefined}
  >
    <select id="{uid}-scale" class="select" bind:value={draft.display.dd_virtual_display_scale}>
      <option value="">Use the host setting</option>
      {#if unknownDisplay('dd_virtual_display_scale')}
        <option value={draft.display.dd_virtual_display_scale}>{draft.display.dd_virtual_display_scale} (not a scale)</option>
      {/if}
      {#each DISPLAY_OVERRIDE_OPTIONS.dd_virtual_display_scale as option (option.value)}
        <option value={option.value}>{option.label}</option>
      {/each}
    </select>
  </Field>
</div>
<Toggle
  label="Always use a virtual display"
  hint="Always create a virtual display sized for this device, even when the host streams a physical monitor."
  bind:checked={draft.always_use_virtual_display}
/>
<Toggle
  label="Remember display resolution and scale"
  hint={`Saves resolution and scaling changes you make in Windows on this device's virtual display for future streams. An explicit Display mode above or host scaling override takes precedence.${draft.remember_display_mode && draft.remembered_resolution ? ` Kept now: ${draft.remembered_resolution}${draft.remembered_scale ? ` at ${draft.remembered_scale}%` : ''}.` : draft.remember_display_mode && draft.remembered_scale ? ` Kept now: ${draft.remembered_scale}% scale.` : ''}`}
  bind:checked={draft.remember_display_mode}
/>

<style>
  /* A typed mode (2560x1600x120) is monospace; the placeholder is a sentence. */
  .input.mono::placeholder {
    font-family: var(--font);
  }
  .note {
    font-size: var(--text-xs);
    color: var(--muted);
    line-height: 1.45;
  }
  .learned {
    font-size: var(--text-xs);
    color: var(--muted);
    line-height: 1.45;
  }
  .learned .link {
    border: 0;
    padding: 0;
    background: none;
    color: var(--ink-2);
    font-size: inherit;
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
    min-width: 0;
    min-height: 0;
  }
  .learned .link:hover {
    color: var(--ink);
  }
</style>
