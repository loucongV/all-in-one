export function isAbsolutePath(path: string) {
  return /^(?:[a-z]:)?[\\/]/i.test(path)
}

export function hasDirectorySuffix(path: string) {
  return /[\\/]$|(?:^|[\\/])\.\.?$/.test(path)
}
