/**
 * 关掉的是哪一代 Codex 旧模型列表提示（后端的 staleRevision）。
 *
 * 供应商页用应用 id 做 key，离开 Codex 会卸掉面板。记在这里，切到别的应用再回来
 * 还是关掉的。目录或登录换了代，revision 不同，提示重新出现。
 * 不写入 acknowledge：那条只给看不到进程时的提示用。
 */
const dismissedRevisions = new Map<string, string>();

export function readDismissedCodexStaleRevision(
  targetKey = "local",
): string | null {
  return dismissedRevisions.get(targetKey) ?? null;
}

export function dismissCodexStaleRevision(
  revision: string,
  targetKey = "local",
): void {
  dismissedRevisions.set(targetKey, revision);
}

export function resetDismissedCodexStaleRevision(): void {
  dismissedRevisions.clear();
}
