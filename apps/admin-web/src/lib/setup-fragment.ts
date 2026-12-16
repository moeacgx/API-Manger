// Read before the app imports run, then transfer ownership once to the form.
export function takeFragment() {
  const hash = location.hash
  if (!/^#setup(?:=|$)/.test(hash)) return null
  history.replaceState(history.state, '', location.pathname + location.search)
  return /^#setup=[a-f0-9]{64}$/.test(hash) ? hash.slice(7) : ''
}

let initial = takeFragment()
export function consumeFragment() {
  const value = initial ?? takeFragment()
  initial = null
  return value
}
