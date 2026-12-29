/// <reference types="vite/client" />

/** vite define 注入的构建版本号（见 vite.config.ts）——缩略图 URL 的 `&r=` 用。 */
declare const __HC_BUILD_REV__: string

declare module '*.vue' {
  import type { DefineComponent } from 'vue'
  const component: DefineComponent<Record<string, unknown>, Record<string, unknown>, unknown>
  export default component
}