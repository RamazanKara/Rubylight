<script lang="ts">
  // A bare on/off switch. The caller labels it (label for=, or a wrapping
  // label), so the switch can sit in the control column of a setting row.
  let {
    id,
    checked,
    describedby,
    disabled = false,
    onchange,
  }: {
    id?: string;
    checked: boolean;
    describedby?: string;
    /** Shown but not changeable, as for a launcher this PC does not have. */
    disabled?: boolean;
    onchange: (checked: boolean) => void;
  } = $props();
</script>

<span class="switch">
  <input
    {id}
    type="checkbox"
    role="switch"
    {checked}
    {disabled}
    aria-describedby={describedby}
    onchange={(event) => {
      // Controlled: the box shows `checked` until the caller changes it, so a
      // failed save does not leave the switch looking on.
      const next = event.currentTarget.checked;
      event.currentTarget.checked = checked;
      onchange(next);
    }}
  />
  <span class="track" aria-hidden="true"><span class="thumb"></span></span>
</span>

<style>
  .switch {
    position: relative;
    display: inline-grid;
    flex: none;
    width: 44px;
    height: 26px;
  }
  input {
    /* Covers the track (and a larger touch target) so taps reach it. */
    position: absolute;
    inset: -9px 0;
    width: 100%;
    height: calc(100% + 18px);
    margin: 0;
    opacity: 0;
    cursor: pointer;
    z-index: var(--z-base);
  }
  .track {
    position: relative;
    border-radius: var(--radius-pill);
    border: 1px solid var(--line-strong);
    background: var(--control);
    transition:
      background var(--duration-fast),
      border-color var(--duration-fast);
  }
  .thumb {
    position: absolute;
    top: 4px;
    inset-inline-start: 4px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: var(--ink-2);
    transition:
      transform var(--duration-settle) var(--ease-spring),
      width var(--duration-fast);
  }
  input:hover:not(:disabled) + .track {
    border-color: var(--ink-2);
  }
  input:disabled {
    cursor: not-allowed;
  }
  input:disabled + .track {
    opacity: 0.45;
  }
  input:checked + .track {
    background: var(--accent);
    border-color: var(--accent);
  }
  input:checked + .track .thumb {
    background: var(--accent-ink);
    transform: translateX(18px);
  }
  /* RTL: the thumb starts at the right (inset-inline-start), so it must travel left. */
  .switch:dir(rtl) input:checked + .track .thumb {
    transform: translateX(-18px);
  }
  input:focus-visible + .track {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: 2px;
  }
  /* Forced colours take the fills away: the knob and what is on are drawn again. */
  @media (forced-colors: active) {
    .thumb { background: ButtonText; }
    input:checked + .track { background: Highlight; }
    input:checked + .track .thumb { background: HighlightText; }
  }
</style>
