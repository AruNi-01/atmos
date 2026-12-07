import { expect, test } from "bun:test";
import { getProjectGitValidation } from "./project-git-validation";

test("project import distinguishes child repositories, verified empty folders, and incomplete scans", () => {
  const plainFolder = {
    is_valid: true,
    is_git_repo: false,
    suggested_name: "Projects",
    default_branch: null,
    error: null,
  };
  expect(getProjectGitValidation({ ...plainFolder, is_git_repo: true })).toBe("root");
  expect(getProjectGitValidation({ ...plainFolder, has_nested_git_repo: true })).toBe("nested");
  expect(getProjectGitValidation({ ...plainFolder, git_scan_complete: true })).toBe("empty");
  expect(getProjectGitValidation({ ...plainFolder, git_scan_complete: false })).toBe("incomplete");
  expect(getProjectGitValidation(plainFolder)).toBe("incomplete");
});
