const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
const subscribe = update => {
  reduced.addEventListener("change", update);
  return () => reduced.removeEventListener("change", update);
};

export function useReducedMotion(React) {
  return React.useSyncExternalStore(subscribe, () => reduced.matches);
}

export const instant = {duration: 0};
