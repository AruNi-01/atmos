import type { ProjectValidatePathResponse } from "@atmos/api-types/ws/dto/project";

export function getProjectGitValidation(result: ProjectValidatePathResponse) {
  if (result.is_git_repo) return "root";
  if (result.has_nested_git_repo) return "nested";
  return result.git_scan_complete === true ? "empty" : "incomplete";
}
