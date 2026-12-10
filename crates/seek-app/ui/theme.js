// Applies theme / accent / density / preview-pane settings to <html>.
window.SeekTheme = {
  ACCENTS: [['Amber', '#f2b35a'], ['Sky', '#8fc3ff'], ['Mint', '#7fd6a8'], ['Rose', '#f29bb3'], ['Lilac', '#b9a2f5']],
  // The OS theme ('light' / 'dark') as the app reports it; null in the browser preview,
  // where the CSS falls back to prefers-color-scheme.
  system: null,
  /** Whether `theme` ('dark', 'light' or 'system') comes out light. */
  isLight(theme) {
    if (theme === 'system') return this.system ? this.system === 'light' : matchMedia('(prefers-color-scheme: light)').matches;
    return theme === 'light';
  },
  apply(s) {
    if (!s) return;
    const h = document.documentElement;
    h.dataset.theme = s.theme === 'system' && this.system ? this.system : s.theme;
    h.dataset.density = s.density;
    h.style.setProperty('--accent', s.accent);
    const named = this.ACCENTS.find(([, hex]) => hex.toLowerCase() === String(s.accent).toLowerCase());
    h.dataset.accent = named ? named[0].toLowerCase() : 'custom';
    h.classList.toggle('no-preview', !s.preview);
  },
};
