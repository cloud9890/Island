// The outer shell keeps its real dimensions for native hit testing. Only its
// contents change scale, anchored at the notch rather than at screen center.
const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
const subscribe = update => {
  reduced.addEventListener("change", update);
  return () => reduced.removeEventListener("change", update);
};

export function useReducedMotion(React) {
  return React.useSyncExternalStore(subscribe, () => reduced.matches);
}

const arrive = [0.16, 1, 0.3, 1];
export const instant = {duration: 0};
export const tabGlide = {type: "spring", stiffness: 590, damping: 42, mass: 0.8};

// A short crossfade keeps handoffs legible with Windows animations disabled.
export const quietContent = {
  initial: {opacity: 0},
  animate: {opacity: 1, transition: {duration: 0.09}},
  exit: {opacity: 0, pointerEvents: "none", transition: {duration: 0.05}}
};

export const panelContent = {
  initial: {opacity: 0, y: -8, scale: 0.975},
  animate: {opacity: 1, y: 0, scale: 1, transition: {
    delay: 0.035, duration: 0.27, ease: arrive,
    opacity: {delay: 0.035, duration: 0.15}
  }},
  exit: {opacity: 0, y: -5, scale: 0.985, pointerEvents: "none", transition: {duration: 0.105}}
};

export const pillContent = {
  initial: {opacity: 0, y: 4},
  animate: {opacity: 1, y: 0, transition: {duration: 0.19, ease: arrive, delay: 0.035}},
  exit: {opacity: 0, y: -3, pointerEvents: "none", transition: {duration: 0.085}}
};

export const tabContent = {
  initial: direction => ({opacity: 0, x: direction * 16}),
  animate: {opacity: 1, x: 0, transition: {duration: 0.21, ease: arrive}},
  exit: direction => ({
    opacity: 0, x: -direction * 7, pointerEvents: "none", transition: {duration: 0.065}
  })
};

export function useTabDirection(React, index) {
  const previous = React.useRef(index);
  const direction = Math.sign(index - previous.current);
  React.useLayoutEffect(() => { previous.current = index; }, [index]);
  return direction;
}

// Only the selected button's decorative layer travels. Focus, scrolling and
// click targets remain in their final positions throughout the transition.
export function useSettingsHighlight(React, value) {
  const selected = React.useRef(null);
  const last = React.useRef(null);
  React.useLayoutEffect(() => {
    const old = last.current;
    const next = selected.current;
    last.current = next;
    if (!old || !next || old === next || reduced.matches ||
        !old.isConnected || !next.animate || !next.offsetWidth) return;
    const from = old.getBoundingClientRect();
    const to = next.parentElement.getBoundingClientRect();
    // Read the in-flight position before canceling a rapid second selection.
    for (const animation of old.getAnimations()) animation.cancel();
    if (!from.width || !to.width || !to.height) return;
    const dx = from.left - to.left;
    const dy = from.top - to.top;
    next.animate([
      {transform: `translate(${dx}px, ${dy}px) scaleX(${from.width / to.width})`},
      {transform: "none"}
    ], {duration: 225, easing: "cubic-bezier(.2,.85,.25,1)"});
  }, [value]);
  return selected;
}
