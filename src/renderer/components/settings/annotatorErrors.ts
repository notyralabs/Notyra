export function errorKind(error: unknown): string | undefined {
  return typeof error === 'object' && error !== null && 'kind' in error
    ? String(error.kind)
    : undefined
}

export function errorDetail(error: unknown): string {
  if (typeof error === 'object' && error !== null && 'message' in error)
    return String(error.message)
  return errorKind(error) ?? String(error)
}
