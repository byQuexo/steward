// Apply the stored theme before the first paint (no flash). Dark is the default (DESIGN.md).
// A file, not an inline script, so the server's Content-Security-Policy can forbid inline code.
(function () {
  let dark = true;
  try {
    const t = localStorage.getItem('steward.theme');
    if (t === 'light') dark = false;
    else if (t === 'system') dark = window.matchMedia('(prefers-color-scheme: dark)').matches;
  } catch {
    // Storage blocked: keep the default.
  }
  if (dark) document.documentElement.classList.add('dark');
})();
