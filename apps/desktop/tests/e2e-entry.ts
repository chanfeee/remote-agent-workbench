import '@wdio/tauri-plugin';

const reportStartupError = (error: unknown) => {
  document.documentElement.dataset.e2eStartupError ??= String(error).slice(0, 500);
};
window.addEventListener('error', (event) => reportStartupError(event.message));
window.addEventListener('unhandledrejection', (event) => reportStartupError(event.reason));

try {
  const { renderer, renderApp } = await import('../src/main');
  if (renderer) {
    (await import('./performance.fixture')).installPerformanceFixture(renderer);
    (await import('./controls.fixture')).installControlsFixture(renderer);
    renderApp();
  }
} catch (error) {
  reportStartupError(error);
  throw error;
}
