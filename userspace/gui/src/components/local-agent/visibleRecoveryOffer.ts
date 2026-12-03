/** A mounted or preloaded transcript is not evidence the user saw its offer. */
export function whenRecoveryOfferIsVisible(label: Element, onVisible: () => void) {
  let inView = false, observing = true;
  const deliver = () => {
    if (!observing || !inView || document.visibilityState !== 'visible' || !document.hasFocus()) return;
    stop();
    onVisible();
  };
  const observer = new IntersectionObserver(entries => {
    inView = entries.some(entry => entry.target === label && entry.isIntersecting && entry.intersectionRatio > 0);
    deliver();
  });
  function stop() {
    observing = false;
    observer.disconnect();
    document.removeEventListener('visibilitychange', deliver);
    window.removeEventListener('focus', deliver);
  }
  observer.observe(label);
  document.addEventListener('visibilitychange', deliver);
  window.addEventListener('focus', deliver);
  return stop;
}
