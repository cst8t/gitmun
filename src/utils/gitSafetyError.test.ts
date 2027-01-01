import {describe, expect, it} from "vitest";
import i18n from "../i18n";
import {localiseGitSafetyError} from "./gitSafetyError";

const t = i18n.getFixedT("en", "projectView");

describe("localiseGitSafetyError", () => {
  it.each([
    "GITMUN_HUNK_STALE",
    "GITMUN_HUNK_UNSUPPORTED",
    "GITMUN_STASH_LOCKED:C:/repo/.git/refs/stash.lock",
    "GITMUN_STASH_INCONSISTENT:C:/repo/.git/gitmun-stash-cleanup.json",
    "GITMUN_STASH_PATH_BLOCKED:folder/private.env",
    "GITMUN_STASH_NOT_CLEARED",
    "GITMUN_STASH_SAVED_NEWER",
    "GITMUN_STASH_RECOVERY:C:/repo/.git/gitmun-recovery/1",
    "GITMUN_QUICK_PULL_PENDING",
    "GITMUN_INTEGRATION_COLLISION:.env",
    "GITMUN_INTEGRATION_REBASE_INTERACTIVE:pull.rebase",
    "GITMUN_INTEGRATION_REBASE_INVALID:branch.main.rebase",
  ])("explains %s", code => {
    const message = localiseGitSafetyError(`Invalid input: ${code}`, t);
    expect(message).not.toContain("GITMUN_");
    const path = code.split(/:(.*)/)[1];
    if (path) expect(message).toContain(path);
  });

  it("leaves other errors unchanged", () => {
    expect(localiseGitSafetyError("fatal: bad object", t)).toBe("fatal: bad object");
  });
});
