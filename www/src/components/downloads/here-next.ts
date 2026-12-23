/** What happens after the button for this device (HereLink.astro, marked data-then): the file is on its way, or the App
 *  Store has opened, and the page shows how it goes on. The link itself does what every link does. */
export function goOn(): void {
  const slip = document.querySelector<HTMLElement>('[data-slip]')
  if (!slip) return
  document.addEventListener('click', (event) => {
    if (!(event.target as Element).closest('[data-then]')) return
    slip.classList.add('got')
    // the browser first shows its own sign that something is coming
    if (!slip.contains(event.target as Node))
      setTimeout(() => slip.scrollIntoView({ block: 'start', behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' }), 350)
  })
}
