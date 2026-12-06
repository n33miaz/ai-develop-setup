import ts from 'typescript'
import { describe, expect, it } from 'vitest'

const sources = import.meta.glob<string>(['../**/*.tsx', '!../**/*.test.tsx'], {
  eager: true,
  query: '?raw',
  import: 'default',
})

/** Props whose string value is read or shown to the user. */
const VISIBLE_PROPS = new Set(['aria-label', 'placeholder', 'title', 'alt'])

/** Exact technical literals that may stay in a component. Never add a phrase. */
const ALLOWED_LITERALS = new Set<string>([])

const HAS_LETTER = /\p{L}/u
const URL_LITERAL = /^[a-z][a-z0-9+.-]*:\/\/\S+$/i

function isAllowed(text: string): boolean {
  const value = text.trim()
  return !HAS_LETTER.test(value) || URL_LITERAL.test(value) || ALLOWED_LITERALS.has(value)
}

/** Text pieces an expression can render directly: literals, template heads and branches. */
function literalPieces(node: ts.Node): string[] {
  if (ts.isStringLiteralLike(node)) return [node.text]
  if (ts.isTemplateExpression(node)) {
    return [
      node.head.text,
      ...node.templateSpans.flatMap((span) => [
        ...literalPieces(span.expression),
        span.literal.text,
      ]),
    ]
  }
  if (
    ts.isParenthesizedExpression(node) ||
    ts.isAsExpression(node) ||
    ts.isSatisfiesExpression(node) ||
    ts.isNonNullExpression(node) ||
    ts.isTypeAssertionExpression(node)
  ) {
    return literalPieces(node.expression)
  }
  if (ts.isConditionalExpression(node)) {
    return [...literalPieces(node.whenTrue), ...literalPieces(node.whenFalse)]
  }
  if (ts.isBinaryExpression(node)) {
    const op = node.operatorToken.kind
    // The left side of && is a condition; with || it is shown when truthy.
    if (op === ts.SyntaxKind.AmpersandAmpersandToken) return literalPieces(node.right)
    if (op === ts.SyntaxKind.BarBarToken) {
      return [...literalPieces(node.left), ...literalPieces(node.right)]
    }
    if (op === ts.SyntaxKind.PlusToken) {
      const folded = foldConstant(node)
      if (folded !== undefined) return [folded]
      return [...literalPieces(node.left), ...literalPieces(node.right)]
    }
    // A comma expression evaluates to its last operand.
    if (op === ts.SyntaxKind.CommaToken) return literalPieces(node.right)
    if (op === ts.SyntaxKind.QuestionQuestionToken) {
      return [...literalPieces(node.left), ...literalPieces(node.right)]
    }
  }
  return []
}

/** Value of an expression made only of string literals joined with `+`. */
function foldConstant(node: ts.Node): string | undefined {
  if (ts.isStringLiteralLike(node)) return node.text
  if (ts.isParenthesizedExpression(node)) return foldConstant(node.expression)
  if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken) {
    const left = foldConstant(node.left)
    const right = foldConstant(node.right)
    return left === undefined || right === undefined ? undefined : left + right
  }
  return undefined
}

export function findScreenText(fileName: string, source: string): string[] {
  const file = ts.createSourceFile(
    fileName,
    source,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TSX,
  )
  const found: string[] = []
  const report = (node: ts.Node, kind: string, text: string) => {
    const { line } = file.getLineAndCharacterOfPosition(node.getStart(file))
    found.push(`${fileName}:${String(line + 1)} ${kind} ${JSON.stringify(text.trim())}`)
  }
  const visit = (node: ts.Node) => {
    if (ts.isJsxText(node) && !isAllowed(node.text)) report(node, 'jsx-text', node.text)
    if (ts.isJsxExpression(node) && node.expression && !ts.isJsxAttribute(node.parent)) {
      for (const piece of literalPieces(node.expression)) {
        if (!isAllowed(piece)) report(node, 'jsx-literal', piece)
      }
    }
    if (ts.isJsxAttribute(node) && VISIBLE_PROPS.has(node.name.getText(file)) && node.initializer) {
      const value = ts.isJsxExpression(node.initializer)
        ? node.initializer.expression
        : node.initializer
      for (const piece of value ? literalPieces(value) : []) {
        if (!isAllowed(piece)) report(node, node.name.getText(file), piece)
      }
    }
    ts.forEachChild(node, visit)
  }
  visit(file)
  return found
}

describe('screen text goes through the translator', () => {
  it('finds no fixed visible text in the components', () => {
    const files = Object.entries(sources)
    expect(files.length).toBeGreaterThan(0)
    const found = files.flatMap(([path, source]) => findScreenText(path.replace('../', ''), source))
    expect(found).toEqual([])
  })

  it('flags fixed JSX text and literal visible props', () => {
    const source = [
      'export const A = () => (',
      '  <main aria-label="Main" title={`Hi`} placeholder={ok ? t("k") : "Type here"} alt={`${busy ? "Saving" : "Save"}`}>',
      '    Hello',
      '    {flag && "Saved"}',
      '    {`Done ${n}`}',
      '    <input placeholder={"Search " + category} />',
      '  </main>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toHaveLength(9)
  })

  it('accepts translated text, symbols, urls and non-visible props', () => {
    const source = [
      'export const A = () => (',
      '  <a href="https://example.test/x" className="box" aria-label={t("k")} title={`${t("k")}: ${n}`}>',
      '    {t("k")} · {" "} / {"→"}',
      '  </a>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toEqual([])
  })

  it('ignores conditions that are never displayed', () => {
    const source = [
      'export const A = () => (',
      '  <p>',
      "    {(lang === 'en' ? 'en' : '') && t('screen.title')}",
      '  </p>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toEqual([])
  })

  it('flags text on the left of || because it can be shown', () => {
    const source = [
      'export const A = () => (',
      "  <p>{(mode === 'dark' ? 'dark' : 'light') || t('screen.title')}</p>",
      ')',
    ].join('\n')
    const found = findScreenText('a.tsx', source)
    expect(found).toHaveLength(2)
    expect(found.join('\n')).toContain('"dark"')
    expect(found.join('\n')).toContain('"light"')
  })

  it('still flags fixed text shown by a short-circuit', () => {
    const source = ['export const A = () => (', '  <p>{ready && "Saved"}</p>', ')'].join('\n')
    expect(findScreenText('a.tsx', source)).toHaveLength(1)
  })

  it('accepts a url built from constant parts', () => {
    const source = [
      'export const A = () => (',
      '  <p>',
      '    {"https://" + "example.test"}',
      '    {("https://" + "example") + ".test"}',
      '  </p>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toEqual([])
  })

  it('flags text hidden behind a template substitution', () => {
    const source = [
      'export const A = () => (',
      '  <p title={`${busy ? "Saving" : "Save"} ${n}`}>',
      '    {`${a && "Saved"}`}',
      '    {`${`${x ? "Deep" : t("k")}`}`}',
      '    {`${n} items`}',
      '  </p>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toHaveLength(5)
  })

  it('flags text joined with + around translated or dynamic parts', () => {
    const source = [
      'export const A = () => (',
      '  <p>',
      '    {count + " items"}',
      '    {"Search " + (x ? "a" : "b")}',
      '    {t("k") + (x ? "Open" : "")}',
      '    {x + `${y ? "Closed" : ""}` + z}',
      '  </p>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toHaveLength(6)
  })

  it('flags text behind non-null, satisfies and comma wrappers', () => {
    const source = [
      'export const A = () => (',
      '  <p>',
      '    {("Hi")!}',
      '    {"Bye" satisfies string}',
      '    {(x ? "Yes" : "No")!}',
      '    {`${("Inner")!}`}',
      '    {(a, "Comma")}',
      '  </p>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toHaveLength(6)
  })

  it('accepts wrapped translated text', () => {
    const source = [
      'export const A = () => (',
      '  <p>{t("k")!}{`${t("k")!} ${n}`}{(a, t("k"))}{x + " " + y}</p>',
      ')',
    ].join('\n')
    expect(findScreenText('a.tsx', source)).toEqual([])
  })
})
