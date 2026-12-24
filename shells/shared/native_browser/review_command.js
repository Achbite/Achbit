(function reviewCommand({ action, reviewId, id, palette }) {
  // Editing a saved note reuses its annotation ID. An old poll or acknowledgement
  // must not read or clear that note in a newer review of the same page.
  const state = window.__achbitReview;
  const current = state?.reviewId === reviewId ? state : null;
  if (action === 'reviewRead') {
    if (current?.active && palette) current.applyPalette(palette);
    return JSON.parse(JSON.stringify({
      active: Boolean(current?.active),
      exitReason: current?.exitReason ?? null,
      pending: current?.pending ?? null,
    }));
  }
  if (action === 'reviewAcknowledge') {
    current?.acknowledge(id);
    return { ok: true };
  }
  if (action === 'reviewEnd') current?.dispose();
  return { active: Boolean(state?.active) };
})
