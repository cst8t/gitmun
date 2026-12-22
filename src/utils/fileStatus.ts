// Git reports "A " or "AM", gix reports "added", and untracked rows use "new".
export function isNewFileStatus(status: string): boolean {
  const code = status.toLowerCase();
  return code === "new" || code.startsWith("a");
}
