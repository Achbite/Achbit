import { pdfDocumentAssets } from '../../vite.pdf';
import { markdownAliases } from '../../vite.markdown';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { fileURLToPath } from 'node:url';
export default defineConfig({
  root: fileURLToPath(new URL('../..', import.meta.url)),
  base: './',
  resolve: { alias: markdownAliases },
  plugins: [react(), pdfDocumentAssets()],
  build: { outDir: '../../.task-artifacts/manual-preview', emptyOutDir: true,
    rollupOptions: { input: {
      completion: fileURLToPath(new URL('../../completion.html', import.meta.url)),
      typography: fileURLToPath(new URL('./typography.html', import.meta.url)),
      uiComponents: fileURLToPath(new URL('./ui-components.html', import.meta.url)),
      sendEcho: fileURLToPath(new URL('./send-echo.html', import.meta.url)),
      sessionHandoff: fileURLToPath(new URL('./session-handoff.html', import.meta.url)),
      readerWorkbench: fileURLToPath(new URL('./reader-workbench.html', import.meta.url)),
      liveWindows: fileURLToPath(new URL('./live-windows.html', import.meta.url)),
      reader: fileURLToPath(new URL('./reader.html', import.meta.url)),
      approvalModel: fileURLToPath(new URL('./approval-model.html', import.meta.url)),
      contextSettings: fileURLToPath(new URL('./context-settings.html', import.meta.url)),
      externalAccount: fileURLToPath(new URL('./external-account.html', import.meta.url)),
      settingsLayout: fileURLToPath(new URL('./settings-layout.html', import.meta.url)),
      composer: fileURLToPath(new URL('./composer.html', import.meta.url)),
      permissions: fileURLToPath(new URL('./permissions.html', import.meta.url)),
      pathPicker: fileURLToPath(new URL('./path-picker.html', import.meta.url)),
      contentImageExport: fileURLToPath(new URL('./content-image-export.html', import.meta.url)),
      imageReview: fileURLToPath(new URL('./image-review.html', import.meta.url)),
      followModel: fileURLToPath(new URL('./follow-model.html', import.meta.url)),
      usageWidget: fileURLToPath(new URL('./usage-widget.html', import.meta.url)),
      previewLayout: fileURLToPath(new URL('./preview-layout.html', import.meta.url)),
      viewport: fileURLToPath(new URL('./viewport.html', import.meta.url)),
      messages: fileURLToPath(new URL('./messages.html', import.meta.url)),
      statusReminders: fileURLToPath(new URL('./status-reminders.html', import.meta.url)),
      focusPanels: fileURLToPath(new URL('./focus-panels.html', import.meta.url)),
      modelPanel: fileURLToPath(new URL('./model-panel.html', import.meta.url)),
    } } },
});
