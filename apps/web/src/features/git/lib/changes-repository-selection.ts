import type { DiscoveredGitRepository } from "@atmos/api-types/ws/dto/git";

export function selectChangesRepository(
  repositories: readonly DiscoveredGitRepository[],
  rememberedPath: string | null,
): string | null {
  return (
    repositories.find((repo) => repo.path === rememberedPath)?.path ??
    repositories.find((repo) => repo.relative_path === "")?.path ??
    repositories[0]?.path ??
    null
  );
}
