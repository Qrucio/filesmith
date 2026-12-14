import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './index.css'
import App from './App.tsx'

// Chromium shrinks the layout viewport when the on-screen keyboard opens.
// WebKit rejects the key with a console error, so only add it where it works.
const viewport = document.querySelector<HTMLMetaElement>('meta[name="viewport"]')
if (viewport && 'userAgentData' in navigator) {
  viewport.content += ', interactive-widget=resizes-content'
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
