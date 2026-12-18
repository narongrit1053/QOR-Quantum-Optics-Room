import { initHero } from "./hero.js";
import { initStory } from "./story.js";

const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

initHero();

// Scroll story: one progress value p (0 = 3D outline bench, 1 = 2D top view) drives the canvas and, as --p, the captions and the switch.
const story = document.querySelector(".story");
const sticky = story?.querySelector(".story-sticky");
const canvas = story?.querySelector(".story-canvas");
if (canvas) {
  let p = 1;
  const render = initStory(canvas, () => p);
  if (reduced) render();
  else {
    let active = false, queued = false;
    const update = () => {
      queued = false;
      const r = story.getBoundingClientRect();
      p = Math.min(1, Math.max(0, -r.top / (r.height - innerHeight)));
      sticky.style.setProperty("--p", p.toFixed(4));
      render();
    };
    const onScroll = () => { if (active && !queued) { queued = true; requestAnimationFrame(update); } };
    new IntersectionObserver(([e]) => { active = e.isIntersecting; onScroll(); }, { rootMargin: "100px" }).observe(story);
    addEventListener("scroll", onScroll, { passive: true });
    addEventListener("resize", onScroll);
    update();
  }
}
