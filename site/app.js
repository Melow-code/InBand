'use strict';
const $ = id => document.getElementById(id);

$('copy').addEventListener('click', async () => {
  const label = document.querySelector('.copy'), line = $('line');
  try {
    await navigator.clipboard.writeText(line.textContent);
    label.textContent = $('copied').textContent = 'Copied';
  } catch {
    line.scrollIntoView({ block: 'center' });
    getSelection().selectAllChildren(line);
  }
  setTimeout(() => { label.textContent = 'Copy'; $('copied').textContent = ''; }, 2000);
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
loop.lastElementChild.addEventListener('error', () => { pause.hidden = true; });
new IntersectionObserver(all => { seen = all.at(-1).isIntersecting; sync(); }).observe(loop);
