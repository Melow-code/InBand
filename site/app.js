'use strict';
const $ = id => document.getElementById(id);

$('copy').addEventListener('click', async () => {
  const label = document.querySelector('.copy');
  try {
    await navigator.clipboard.writeText("curl --proto '=https' --tlsv1.2 -fsSL https://github.com/Melow-code/InBand/releases/latest/download/install.sh | sh");
    label.textContent = 'Copied';
  } catch { label.textContent = 'Failed'; }
  setTimeout(() => { label.textContent = 'Copy'; }, 2000);
});
if (!/Windows/.test(navigator.userAgent)) $('dl').before($('copy'));

// The loop plays while it is on screen. Reduced motion keeps the still picture until the button is pressed.
const loop = $('loop'), pause = $('pause');
let on = !matchMedia('(prefers-reduced-motion: reduce)').matches, seen = false;
function sync() {
  if (on && seen) loop.play().catch(() => {}); else loop.pause();
  pause.classList.toggle('off', !on);
  pause.setAttribute('aria-label', on ? 'Pause the animation' : 'Play the animation');
}
pause.hidden = false;
pause.addEventListener('click', () => { on = !on; sync(); });
new IntersectionObserver(([e]) => { seen = e.isIntersecting; sync(); }).observe(loop);
