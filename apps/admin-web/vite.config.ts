import { fileURLToPath, URL } from 'node:url'
import tailwindcss from '@tailwindcss/vite'
import vue from '@vitejs/plugin-vue'
import { loadEnv } from 'vite'
import { defineConfig } from 'vitest/config'
import { resolveProxyTarget } from './vite.proxy.ts'

// 代理只读取 ADMIN_ 前缀变量：不带 VITE_ 前缀，不会被注入浏览器代码。
export default defineConfig(({ mode }) => {
  const root = fileURLToPath(new URL('.', import.meta.url))
  const env = loadEnv(mode, root, 'ADMIN_')
  const target = resolveProxyTarget(env.ADMIN_API_PROXY_TARGET)
  const proxy = { '/api': { target, headers: { origin: target } } }

  return {
    plugins: [vue(), tailwindcss()],
    resolve: {
      alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
    },
    server: { host: '127.0.0.1', port: 5173, proxy },
    preview: { host: '127.0.0.1', port: 4173, proxy },
    test: {
      environment: 'jsdom',
      include: ['src/**/*.test.ts', 'vite.proxy.test.ts'],
      // 单测运行器整体限制在 60 秒内：单用例/钩子 5 秒，CI 步骤另设 1 分钟超时。
      testTimeout: 5000,
      hookTimeout: 5000,
      teardownTimeout: 5000,
      restoreMocks: true,
      unstubGlobals: true,
    },
  }
})
