export function stripFrontMatter(rawContent: string): string {
  if (!rawContent.startsWith('---\n')) return rawContent

  const endIndex = rawContent.indexOf('\n---\n', 4)
  if (endIndex === -1) return rawContent

  return rawContent.substring(endIndex + 5)
}

/** 引用符がなくても、必ず同じ文字列として読める YAML の値 */
const PLAIN_YAML_STRING = /^\p{L}(?:[\p{L}\p{N} _./()-]*[\p{L}\p{N}_./()-])?$/u
const YAML_KEYWORD = /^(?:true|false|null|yes|no|on|off|y|n)$/i

/**
 * 文字列を YAML の値として書き出す。`:` や `#` を含む題名、数値に見える題名などは
 * 引用符で囲む（JSON の文字列は YAML の二重引用符付き文字列として有効）。
 */
export function toYamlString(value: string): string {
  return PLAIN_YAML_STRING.test(value) && !YAML_KEYWORD.test(value)
    ? value
    : JSON.stringify(value)
}
