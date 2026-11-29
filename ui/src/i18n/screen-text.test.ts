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
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)) {
    return literalPieces(node.expression)
  }
  if (ts.isConditionalExpression(node)) {
    return [...literalPieces(node.whenTrue), ...literalPieces(node.whenFalse)]
  }
  if (ts.isBinaryExpression(node)) {
    const op = node.operatorToken.kind
    if (
      op === ts.SyntaxKind.AmpersandAmpersandToken ||
      op === ts.SyntaxKind.PlusToken ||
      op === ts.SyntaxKind.BarBarToken ||
      op === ts.SyntaxKind.QuestionQuestionToken
    ) {
      return [...literalPieces(node.left), ...literalPieces(node.right)]
    }
  }
  return []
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
})
