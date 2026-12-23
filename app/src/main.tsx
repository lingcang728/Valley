import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { installGlassTips, installMotionInterrupt } from '@alightjs/core'
import './styles.css'
import { App } from './App'
import { applyStoredTheme } from './lib/theme'

applyStoredTheme()
installMotionInterrupt()
installGlassTips()

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
