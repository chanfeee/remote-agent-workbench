import '@wdio/tauri-plugin';

const { renderer } = await import('../src/main');
if (renderer) {
  (await import('./performance.fixture')).installPerformanceFixture(renderer);
  (await import('./controls.fixture')).installControlsFixture(renderer);
}
