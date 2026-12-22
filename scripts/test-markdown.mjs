import assert from 'node:assert/strict'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

// Load the actual TSX component through Vite, without a WebView or a running executor.
const server = await createServer({ server: { middlewareMode: true, hmr: false, watch: null }, appType: 'custom' })
try {
  const { RichMessage } = await server.ssrLoadModule('/src/views/components/RichMessage.tsx')
  const render = content => renderToStaticMarkup(createElement(RichMessage, { content }))

  const answer = render('第一段\r\n下一行\r\n\r\n## 一、身份类\r\n- **提问**\r\n  - 嵌套\r\n\r\n## 二、文字类')
  assert.match(answer, /第一段<br/)
  assert.match(answer, /<h2>一、身份类<\/h2>/)
  assert.match(answer, /<strong>提问<\/strong>/)
  assert.match(answer, /<ul>[\s\S]*<ul>[\s\S]*嵌套/)
  assert.match(answer, /<h2>二、文字类<\/h2>/)
  for (let n = 1; n <= 6; n++) {
    assert.ok(render('#'.repeat(n) + ' 标题').includes(`<h${n}>标题</h${n}>`))
  }

  const blocks = render('> 引用\n\n3. 步骤\n\n- [x] 完成\n\n| 名称 | 状态 |\n|---|---|\n| 项目 | OK |')
  for (const fragment of ['<blockquote>', '<ol start="3">', 'type="checkbox"', '<table>', '<td>OK</td>']) {
    assert.ok(blocks.includes(fragment), fragment)
  }
  const code = render('`E:\\dsh_tmp`\n\n```ts\n## 原文\nconst x = 1\n```')
  assert.match(code, /<code>E:\\dsh_tmp<\/code>/)
  assert.match(code, /aria-label="复制代码"/)
  assert.match(code, /class="language-ts">## 原文/)
  assert.doesNotMatch(code, /<h2>/)

  const links = render('[外链](https://example.org) [拒绝](javascript:alert) ![图](https://example.org/pixel) <script>alert(1)</script>')
  assert.match(links, /href="https:\/\/example.org"/)
  assert.doesNotMatch(links, /href="javascript:|<img\b|<script>/i)
  console.log('Markdown rendering checks passed')
} finally {
  await server.close()
}
