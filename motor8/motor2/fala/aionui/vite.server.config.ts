import { mergeConfig } from 'vite';
import rendererConfig from './vite.renderer.config';

export default mergeConfig(rendererConfig, {
  server: {
    host: true,
    port: 5173,
    strictPort: true,
    hmr: false,
    allowedHosts: 'all',
    cors: true,
  },
});
