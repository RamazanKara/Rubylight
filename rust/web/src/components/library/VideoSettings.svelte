<script lang="ts">
  import Field from '../Field.svelte';
  import Toggle from '../Toggle.svelte';
  import NumberField from './NumberField.svelte';
  import ChoiceField, { type Choice } from './ChoiceField.svelte';
  import type { AppDraft } from './draft.svelte';

  let { draft }: { draft: AppDraft } = $props();

  const uid = $props.id();
  /** display_session.rs reads the legacy switch only while the app has no Frame generation value of its own. */
  const generates = $derived(draft.text('frame-generation-mode').trim() !== '');

  const GENERATION: Choice[] = [
    { value: 'game-provided', label: 'Provided by the game', hint: 'The game generates its own frames (such as FSR or DLSS frame generation).' },
    {
      value: 'lossless-scaling',
      label: 'Lossless Scaling',
      hint: 'Lossless Scaling generates frames while capping the game to half the target rate. Configure under Lossless Scaling below.',
    },
  ];

  const GAMEPADS: Choice[] = [
    { value: 'auto', label: 'Automatic' },
    { value: 'vhf_xbox_one', label: 'Xbox One' },
    { value: 'vhf_xbox', label: 'Xbox Series' },
    { value: 'vhf_ds4', label: 'DualShock 4' },
    { value: 'vhf_ds5', label: 'DualSense', hint: 'If a game drifts the camera or cursor with no input, switch to DualSense with waveform haptics (USB/IP) or Xbox Series.' },
    { value: 'usbip_ds5', label: 'DualSense with waveform haptics (USB/IP)', hint: 'Requires usbip-win2 on the host. Start the game after connecting the controller.' },
    { value: 'usbip_switch2', label: 'Switch 2 Pro (USB/IP)', hint: 'Requires usbip-win2 on the host. Start the game after connecting the controller.' },
    { value: 'vhf_switch', label: 'Switch Pro' },
    { value: 'vhf_steam', label: 'Steam Controller', hint: 'Requires the latest virtual gamepad driver; re-run Rubylight setup if unavailable.' },
    { value: 'vigem_x360', label: 'Xbox 360 (ViGEmBus)', hint: 'Requires ViGEmBus on the host for tools such as reWASD.' },
    { value: 'vigem_ds4', label: 'DualShock 4 (ViGEmBus)', hint: 'Requires ViGEmBus on the host for tools such as reWASD. Keeps touchpad, motion, and lightbar.' },
  ];
</script>

<div class="video">
  <div class="form-grid">
    <Field
      label="Prefer 10-bit SDR"
      id="{uid}-sdr"
      hint="Sends 10-bit SDR instead of HDR when a device requests HDR (less banding, no HDR output). Requires HEVC or AV1."
    >
      <select
        id="{uid}-sdr"
        class="select"
        bind:value={() => draft.tristate('prefer-10bit-sdr'), (value) => draft.setTristate('prefer-10bit-sdr', value)}
      >
        <option value="">Use the host setting</option>
        <option value="on">On</option>
        <option value="off">Off</option>
      </select>
    </Field>
    <ChoiceField
      {draft}
      key="frame-generation-mode"
      label="Frame generation"
      hint="Tells the host this app generates frames so the frame limiter paces the stream correctly."
      empty="None"
      options={GENERATION}
    />
    <ChoiceField
      {draft}
      key="gamepad"
      label="Virtual controller type"
      hint="Controller model shown to games for this app. Automatic matches each client’s physical controller; choose Xbox Series or DualSense (USB/IP) if a game has phantom camera drift."
      options={GAMEPADS}
    />
    <NumberField
      {draft}
      key="absolute-left-release-delay"
      label="Touch and pen click delay"
      hint="Delay (0 to 1000 ms) before releasing a touch or pen tap. Raise if a game misses taps; leave empty to use the host setting."
      placeholder="10"
      unit="ms"
    />
    <Field
      label="Native pen and touch"
      id="{uid}-native-pen-touch"
      hint="Send stylus and touchscreen input directly to Windows as native pen and touch events. Turn off to fall back to mouse input."
    >
      <select
        id="{uid}-native-pen-touch"
        class="select"
        bind:value={() => draft.tristate('native-pen-touch'), (value) => draft.setTristate('native-pen-touch', value)}
      >
        <option value="">Use the host setting</option>
        <option value="on">On</option>
        <option value="off">Off</option>
      </select>
    </Field>
  </div>

  <div class="toggles">
    <Toggle
      label="Legacy frame generation capture fix"
      hint={generates
        ? 'Not used: Frame generation above is set and takes its place.'
        : 'Legacy pacing fix for generated frames on physical monitors. Prefer Frame generation above for new apps.'}
      disabled={generates}
      bind:checked={() => draft.flag('gen1-framegen-fix'), (value) => draft.setFlag('gen1-framegen-fix', value)}
    />
  </div>
</div>

<style>
  .video {
    display: grid;
    gap: var(--space-5);
  }
  .toggles {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 280px), 1fr));
    gap: var(--space-4) var(--space-5);
  }
</style>
