import { useCallback, useEffect, useState } from 'react'

let dismiss: (() => void) | undefined

export function closePopup() {
  const close = dismiss
  dismiss = undefined
  close?.()
}

/** Keep the anchor mounted. Only its own state and the previously open popup change. */
export function usePopup() {
  const [open, setOpen] = useState(false)
  const close = useCallback(() => setOpen(false), [])
  useEffect(() => () => {
    if (dismiss === close) dismiss = undefined
  }, [close])
  const onOpenChange = useCallback((next: boolean) => {
    if (next && dismiss !== close) {
      closePopup()
      dismiss = close
    } else if (!next && dismiss === close) {
      dismiss = undefined
    }
    setOpen(next)
  }, [close])
  return { open, onOpenChange }
}
