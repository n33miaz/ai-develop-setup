export const DEFAULT_LEAVE_KEY = 'Ctrl+Shift+X'

const MODIFIERS = ['Ctrl', 'Alt', 'Shift', 'Meta'] as const
type Modifier = (typeof MODIFIERS)[number]

export interface LeaveKey {
  /** Texto mostrado na dica, na ordem em que os modificadores costumam aparecer. */
  label: string
  matches(event: KeyboardEvent): boolean
}

function parse(combination: string): LeaveKey | undefined {
  const parts = combination.split('+').map((part) => part.trim())
  const key = parts.pop()
  if (!key) return undefined
  const held = new Set<Modifier>()
  for (const part of parts) {
    const modifier = MODIFIERS.find((name) => name.toLowerCase() === part.toLowerCase())
    if (!modifier) return undefined
    held.add(modifier)
  }
  // Uma tecla de texto sem Ctrl, Alt ou Meta deixaria de poder ser digitada.
  const isCharacter = /^.$/u.test(key)
  if (isCharacter && !held.has('Ctrl') && !held.has('Alt') && !held.has('Meta')) return undefined
  const name = isCharacter ? key.toUpperCase() : key
  const code = /^[a-z]$/i.test(key) ? `Key${name}` : undefined
  return {
    label: [...MODIFIERS.filter((modifier) => held.has(modifier)), name].join('+'),
    matches(event) {
      if (
        event.ctrlKey !== held.has('Ctrl') ||
        event.altKey !== held.has('Alt') ||
        event.shiftKey !== held.has('Shift') ||
        event.metaKey !== held.has('Meta')
      )
        return false
      if (event.key.toLowerCase() === key.toLowerCase()) return true
      // Em teclado sem letras latinas, ou quando Alt troca a letra, vale a posição física da tecla.
      return code === event.code && !/^[a-z]$/i.test(event.key)
    },
  }
}

/** Lê algo como `Ctrl+Shift+X`; um valor inválido cai no padrão, para o teclado nunca ficar preso. */
export function parseLeaveKey(combination: string): LeaveKey {
  const parsed = parse(combination) ?? parse(DEFAULT_LEAVE_KEY)
  if (!parsed) throw new Error('invalid default leave key')
  return parsed
}
