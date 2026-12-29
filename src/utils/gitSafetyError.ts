import type {TFunction} from "i18next";

const MERGE_HOOK_ROLLBACK_FAILED = "GITMUN_MERGE_HOOK_ROLLBACK_FAILED";
const MERGE_HOOK_ROLLBACK_INCOMPLETE = "GITMUN_MERGE_HOOK_ROLLBACK_INCOMPLETE";

export function localiseGitSafetyError(error: unknown, t: TFunction<"projectView">): string {
  const message = String(error);
  const match = message.match(/^(?:Invalid input: )?(GITMUN_(?:HUNK|QUICK_PULL|REVIEW|STASH|RESET|INTEGRATION)_[A-Z_]+)(?::([\s\S]+))?$/);
  return match ? t(`safetyErrors.${match[1]}`, {path: match[2], defaultValue: message}) : message;
}

export function localiseMergeHookRollbackError(error: unknown, t: TFunction<"projectView">): string {
  const message = String(error);
  if (message.includes(MERGE_HOOK_ROLLBACK_FAILED)) return t("toast.mergeHookRollbackFailed");
  if (message.includes(MERGE_HOOK_ROLLBACK_INCOMPLETE)) return t("toast.mergeHookRollbackIncomplete");
  return localiseGitSafetyError(error, t);
}
