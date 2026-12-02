<script lang="ts">
  import Field from '../Field.svelte';
  import { COUCH_KEYBOARD_CHORDS, COUCH_OPEN_WITH_OPTIONS } from '../devices/device';
  import ChoiceField from './ChoiceField.svelte';
  import NumberField from './NumberField.svelte';
  import type { AppDraft } from './draft.svelte';

  let { draft }: { draft: AppDraft } = $props();

  const uid = $props.id();
</script>

<div class="form-grid">
  <Field
    label="Keep PC audio playing"
    id="{uid}-host-audio"
    hint="Keep audio playing on this PC's speakers for this app instead of muting them with virtual speakers."
  >
    <select
      id="{uid}-host-audio"
      class="select"
      bind:value={() => draft.tristate('play-audio-on-pc'), (value) => draft.setTristate('play-audio-on-pc', value)}
    >
      <option value="">Use the host setting</option>
      <option value="on">On</option>
      <option value="off">Off</option>
    </select>
  </Field>
  <Field
    label="Night mode"
    id="{uid}-night"
    hint="Reduces loud spikes and boosts quiet dialogue for this app."
  >
    <select
      id="{uid}-night"
      class="select"
      bind:value={() => draft.tristate('audio-night-mode'), (value) => draft.setTristate('audio-night-mode', value)}
    >
      <option value="">Use the host setting</option>
      <option value="on">On</option>
      <option value="off">Off</option>
    </select>
  </Field>
  <Field
    label="Headphone surround"
    id="{uid}-surround"
    hint="Converts PC surround sound into directional stereo audio for headphones for this app. Turn off for speakers."
  >
    <select
      id="{uid}-surround"
      class="select"
      bind:value={() => draft.tristate('audio-headphone-surround'), (value) => draft.setTristate('audio-headphone-surround', value)}
    >
      <option value="">Use the host setting</option>
      <option value="on">On</option>
      <option value="off">Off</option>
    </select>
  </Field>
  <Field
    label="Couch menu"
    id="{uid}-couch"
    hint="On-screen overlay menu rendered by this PC over this app's stream. Choose Off if the game uses the trigger buttons."
  >
    <select
      id="{uid}-couch"
      class="select"
      bind:value={() => draft.tristate('couch-menu'), (value) => draft.setTristate('couch-menu', value)}
    >
      <option value="">Use the host setting</option>
      <option value="on">On</option>
      <option value="off">Off</option>
    </select>
  </Field>
  <ChoiceField
    {draft}
    key="couch-menu-open-with"
    label="Couch menu triggers"
    hint="Inputs that can open the couch menu in this app."
    options={COUCH_OPEN_WITH_OPTIONS}
  />
  <Field
    label="Controller shortcut"
    id="{uid}-chord"
    hint="Buttons to hold together to open the couch menu, joined with + (for example, l3+r3 or select). Leave empty to use the host setting."
  >
    <input
      id="{uid}-chord"
      class="input mono"
      type="text"
      placeholder="l3+r3"
      autocomplete="off"
      bind:value={() => draft.text('couch-menu-controller-chord'), (value) => draft.setText('couch-menu-controller-chord', value)}
    />
  </Field>
  <NumberField
    {draft}
    key="couch-menu-hold-ms"
    label="Controller hold duration"
    hint="How long to hold the controller shortcut before opening the couch menu (300 to 3000 ms). Leave empty to use the host setting."
    placeholder="1000"
    unit="ms"
  />
  <NumberField
    {draft}
    key="couch-menu-corner-hold-ms"
    label="Corner hold duration"
    hint="How long to hold the top-left corner with touch, pen, or mouse before opening the couch menu (500 to 3000 ms). Leave empty to use the host setting."
    placeholder="1500"
    unit="ms"
  />
  <ChoiceField
    {draft}
    key="couch-menu-keyboard-chord"
    label="Keyboard shortcut"
    hint="Keyboard combination that opens the couch menu in this app."
    options={COUCH_KEYBOARD_CHORDS}
  />
</div>
